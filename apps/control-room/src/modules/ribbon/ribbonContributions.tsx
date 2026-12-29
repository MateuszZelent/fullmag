import {
  Activity,
  AlertTriangle,
  BarChart3,
  Binary,
  Blend,
  Box,
  BoxSelect,
  Camera,
  CheckCircle,
  Circle,
  Cog,
  Columns2,
  Combine,
  Cylinder,
  Disc,
  Download,
  Eye,
  FlaskConical,
  Focus,
  FolderOpen,
  FunctionSquare,
  Grid3X3,
  Hammer,
  Hexagon,
  Layers3,
  Spline,
  ListChecks,
  Magnet,
  Maximize,
  Maximize2,
  Minus,
  Monitor,
  Move,
  Move3D,
  MousePointer2,
  Pause,
  Play,
  Plus,
  RadioTower,
  RefreshCw,
  Repeat,
  RotateCcw,
  Ruler,
  Save,
  Scissors,
  Sigma,
  SkipForward,
  SlidersHorizontal,
  Sparkles,
  Square,
  Target,
  Trash2,
  Triangle,
  Upload,
  Waves,
  Zap,
} from "lucide-react";
import { VIEW_DIRECTION_COMMANDS } from "@/modules/viewport-3d/public";
import { VIEWPORT_3D_QUALITY_PROFILE_LABELS } from "@/shared/viewport3dQualityLabels";
import { PROBLEM_IR_03_RIGID_TRANSFORM_REASON } from "@/kernel/authoring/objectTranslationMutation";

import {
  MESHING_CAPABILITIES_PATH,
  VISUALIZATION_STATE_PATH,
} from "@/kernel/api/apiPaths";
import { SCALAR_COLOR_PALETTE_ITEMS } from "@/shared/visualization/scalarColorPalette";
import type {
  CommandQueueStatusResource,
  FdmMultilayerLayoutResource,
  FieldCatalogResource,
  LiveStatusResource,
  MeshActiveBuildResource,
  MeshCapabilitiesResource,
  MeshLastSuccessfulBuildResource,
  MeshSemanticsResource,
  MeshSharedDomainManifestResource,
  MeshSummaryResource,
  QuantityCatalogResource,
  SceneResource,
  VisualizationStatePatch,
  VisualizationStateResource,
} from "@/kernel/api/apiTypes";
import {
  fieldCatalogQuantitySupportsSpatialVisualization,
  isScalarSpatialQuantityId,
  normalizeQuantityIdOrDefault,
  sameQuantityId,
} from "@/kernel/api/quantityIds";
import type { AnalyzeModuleId } from "@/kernel/analysis";
import type { CommandRegistry } from "@/kernel/commands/CommandRegistry";
import type { CommandContext, CommandContribution } from "@/kernel/commands/commandTypes";
import type { CommandFeedbackNotice } from "@/kernel/commands/CommandFeedbackController";
import { SESSION_STATUS_RESOURCE_KEY } from "@/kernel/resources/useSessionStatus";
import {
  resolveSessionAuthoringDiscretization,
  resolveSessionDiscretization,
} from "@/kernel/resources/sessionDiscretization";
import {
  resolveActiveLaneOperation,
  type ActiveLaneCapabilitySnapshot,
} from "@/kernel/resources/useActiveLaneCapabilities";
import {
  canonicalVisualizationSceneObjectId,
  type Selection,
  type VisualizationMeshPartLike,
} from "@/kernel/selection/selectionTypes";
import { resolveVisualizationTargetForMeshPart } from "@/kernel/selection/visualizationTargetResolver";
import {
  AIRBOX_VISUALIZATION_TARGET,
  DEFAULT_AIRBOX_VISUALIZATION,
  DEFAULT_OBJECT_VISUALIZATION,
  defaultSurfaceColorSourceForQuantity,
  displayLabelForVisualizationTarget,
  renderModePatch,
  resolveEffectiveVisualizationSettings,
  resolveGlobalObjectVisualizationSettings,
  resolveTargetVisualization,
  resolveVisualizationTargetFromSelection,
  isFdmUniverseOutsideSupportTarget,
  targetForFdmNativeLayer,
  visualizationTargetCapabilities,
  type ObjectVisualizationController,
  type ObjectVisualizationSnapshot,
  type SurfaceColorSource,
  type VisualizationColorMode,
  type VisualizationGeometryScope,
  type VisualizationRenderMode,
  type VisualizationTargetKind,
  type VisualizationTargetPatch,
  type VisualizationTargetRef,
} from "@/kernel/visualization/ObjectVisualizationController";
import {
  meshPipelineStatusTone,
  normalizeMeshPipelineStatus,
  resolveMeshBuildStatusLabel,
} from "@/shared/domain/mesh/buildPipeline";
import {
  interactionSpecsForDiscretization,
  type InteractionDiscretization,
} from "@/shared/domain/physics/interactions";
import { getTextureInspectorUiSnapshot } from "@/shared/domain/magnetization-texture/textureDraftBridge";
import {
  MAGNETIZATION_TEXTURE_CATEGORIES,
  MAGNETIZATION_TEXTURE_PRESETS,
} from "@/shared/domain/magnetization-texture/texturePresets";

import { addAbsorbingBoundaryCommand } from "./absorbingBoundaryCommand";
import type { RibbonMenuNode, RibbonTabContent } from "./ribbonTypes";
import {
  icon,
  C,
  menu,
  radioMenu,
  separator,
  statusMenu,
} from "./ribbonCommon";
import {
  RIBBON_ANALYSIS_SHOW_CHART_AND_FIELD_COMMAND,
  RIBBON_ANALYSIS_SHOW_CHART_COMMAND,
  RIBBON_ANALYSIS_SHOW_FIELD_COMMAND,
  RIBBON_INSPECTOR_OPEN_MAGNETIC_TEXTURE_COMMAND,
  RIBBON_PHYSICS_SELECT_INTERACTION_COMMAND,
  RIBBON_PHYSICS_CREATE_FIELD_DRIVE_COMMAND,
  RIBBON_PHYSICS_CREATE_MASK_ANTENNA_COMMAND,
  RIBBON_PHYSICS_CREATE_FROZEN_SPINS_COMMAND,
  RIBBON_PHYSICS_CREATE_MECHANICAL_BC_COMMAND,
  RIBBON_PHYSICS_CREATE_ACOUSTIC_DRIVE_COMMAND,
  RIBBON_PHYSICS_CREATE_ELECTRIC_BC_COMMAND,
  RIBBON_PHYSICS_CREATE_MECHANICAL_INTERFACE_COMMAND,
  RIBBON_PHYSICS_CREATE_SPIN_INTERFACE_COMMAND,
  RIBBON_PHYSICS_CREATE_SPIN_TRANSPORT_COMMAND,
  RIBBON_PHYSICS_CREATE_TUNNEL_BARRIER_COMMAND,
  RIBBON_PHYSICS_CREATE_EXCHANGE_BIAS_COMMAND,
  RIBBON_PHYSICS_CREATE_INTERFACIAL_ANISOTROPY_COMMAND,
  RIBBON_PHYSICS_CREATE_EXTERNAL_CIRCUIT_COMMAND,
  RIBBON_RESULTS_COMPARE_MODES_AB_COMMAND,
  RIBBON_RESULTS_COMPARE_RUNS_COMMAND,
  RIBBON_RESULTS_COPY_PYTHON_COMMAND,
  RIBBON_RESULTS_EXPORT_DATA_COMMAND,
  RIBBON_RESULTS_EXPORT_FIGURE_COMMAND,
  RIBBON_RESULTS_LAYOUT_2D_COMMAND,
  RIBBON_RESULTS_LAYOUT_3D_COMMAND,
  RIBBON_RESULTS_LAYOUT_CHARTS_COMMAND,
  RIBBON_RESULTS_LAYOUT_SPLIT_2D_COMMAND,
  RIBBON_RESULTS_LAYOUT_SPLIT_3D_COMMAND,
  RIBBON_RESULTS_OPEN_ANALYZE_COMMAND,
  RIBBON_RESULTS_OPEN_FOLDER_BATCH_COMMAND,
  RIBBON_RESULTS_OPEN_POSTPROCESS_COMMAND,
  RIBBON_SELECTION_FOCUS_AIRBOX_COMMAND,
  RIBBON_VISUALIZATION_APPLY_GLOBAL_QUANTITY_COMMAND,
  RIBBON_VISUALIZATION_PATCH_AIRBOX_COMMAND,
  RIBBON_VISUALIZATION_PATCH_DEFAULTS_COMMAND,
  RIBBON_VISUALIZATION_PATCH_STATE_COMMAND,
  RIBBON_VISUALIZATION_PATCH_TARGET_COMMAND,
  RIBBON_VISUALIZATION_RESET_AIRBOX_COMMAND,
  globalQuantityCommandInput,
  openMagneticTextureInspectorCommandInput,
  visualizationAirboxCommandInput,
  visualizationDefaultsCommandInput,
  visualizationStateCommandInput,
  visualizationTargetCommandInput,
} from "./ribbonCommands";
import {
  activeViewTargetSummary,
  buildViewTargetUtilityActions,
  extractRibbonSceneObjects,
  isAirboxLikeVisualizationTarget,
  resolveMaterialsTargetContext,
  resolvePhysicsTargetLabel,
} from "./ribbonTargetContext";

type RibbonVisualizationApi = Pick<
  NonNullable<CommandContext["api"]>["visualization"],
  "patch"
>;
type RibbonResourceInvalidator = Pick<
  NonNullable<CommandContext["resources"]>,
  "invalidate"
>;
type ClipAxis = VisualizationStateResource["clip"]["axis"];

import {
  homeTab,
  viewTab,
  SURFACE_COLOR_SOURCE_ITEMS,
  MESH_RENDER_ITEMS,
  VECTOR_COLOR_ITEMS,
  GEOMETRY_SCOPE_ITEMS,
  VECTOR_COMPONENT_ITEMS,
  quantityItemsForVisualizationTarget,
  SELECTED_SURFACE_COLOR_SOURCE_ITEMS,
  SELECTED_RENDER_ITEMS,
  type FieldComponentPatch,
  type VectorColorModePatch,
  type VectorLayerDomainPatch,
} from "./ribbonTabViews";

const CLIP_AXIS_ITEMS: Array<{ value: ClipAxis; label: string }> = [
  { value: "z", label: "XY plane" },
  { value: "y", label: "XZ plane" },
  { value: "x", label: "YZ plane" },
];
// statusMenu and separator imported from ./ribbonCommon

function physicsInteractionMenu(
  discretization: InteractionDiscretization,
  activeLane: ActiveLaneCapabilitySnapshot | null = null,
  scope: "all" | "global" = "all",
): RibbonMenuNode[] {
  const specs = interactionSpecsForDiscretization(discretization).filter(
    (spec) => scope === "all" || spec.scope === "global",
  );
  const menuId = scope === "global" ? "physics-global" : "physics-interactions";
  const createFieldDriveItem: RibbonMenuNode = {
    type: "item",
    id: "physics-global:add-field-drive",
    label: "Field Drive",
    commandId: RIBBON_PHYSICS_CREATE_FIELD_DRIVE_COMMAND,
  };
  const createMaskAntennaItem: RibbonMenuNode = {
    type: "item",
    id: "physics-global:add-mask-antenna",
    label: "Mask Antenna",
    commandId: RIBBON_PHYSICS_CREATE_MASK_ANTENNA_COMMAND,
  };
  const spinAuthoringItems: RibbonMenuNode[] = scope === "all" &&
    (discretization === "fdm" || discretization === "fem")
    ? [
        {
          type: "label",
          id: "physics-resources:label",
          label: "Transport Resources",
        },
        {
          type: "item",
          id: "physics-resources:spin-transport",
          label: "Spin Transport / SHE",
          disabled: false,
          commandId: RIBBON_PHYSICS_CREATE_SPIN_TRANSPORT_COMMAND,
        },
        {
          type: "item",
          id: "physics-resources:spin-interface",
          label: "Spin Interface",
          disabled: false,
          commandId: RIBBON_PHYSICS_CREATE_SPIN_INTERFACE_COMMAND,
        },
        separator("physics-resources:separator"),
        {
          type: "label",
          id: "physics-mtj:label",
          label: "MTJ & Interface Resources",
        },
        {
          type: "item",
          id: "physics-mtj:tunnel-barrier",
          label: "Tunnel Barrier",
          disabled: false,
          commandId: RIBBON_PHYSICS_CREATE_TUNNEL_BARRIER_COMMAND,
        },
        {
          type: "item",
          id: "physics-mtj:exchange-bias",
          label: "Exchange Bias",
          disabled: false,
          commandId: RIBBON_PHYSICS_CREATE_EXCHANGE_BIAS_COMMAND,
        },
        {
          type: "item",
          id: "physics-mtj:interfacial-anisotropy",
          label: "Interfacial Anisotropy",
          disabled: false,
          commandId: RIBBON_PHYSICS_CREATE_INTERFACIAL_ANISOTROPY_COMMAND,
        },
        {
          type: "item",
          id: "physics-mtj:external-circuit",
          label: "External Circuit",
          disabled: false,
          commandId: RIBBON_PHYSICS_CREATE_EXTERNAL_CIRCUIT_COMMAND,
        },
        separator("physics-mtj:separator"),
      ]
    : [];
  if (specs.length === 0) {
    return [
      ...spinAuthoringItems,
      { type: "label", id: `${menuId}:label`, label: scope === "global" ? "Global Physics" : "Interactions" },
      {
        type: "status",
        id: `${menuId}:unresolved`,
        label: "Lane",
        value: "Discretization unresolved; FDM/FEM controls are unavailable",
        tone: "warning",
      },
      ...(scope === "global" ? [createFieldDriveItem, createMaskAntennaItem] : []),
    ];
  }
  return [
    ...spinAuthoringItems,
    { type: "label", id: `${menuId}:label`, label: scope === "global" ? "Global Physics" : "Interactions" },
    ...specs.map((spec) => {
      const operation = resolveActiveLaneOperation(
        activeLane,
        `interaction.${spec.id}`,
      );
      return {
        type: "item" as const,
        id: `${menuId}:${spec.id}`,
        label: spec.label,
        shortcut: operation.enabled ? undefined : operation.state,
        tooltip: operation.enabled ? undefined : operation.reason,
        disabled: !operation.enabled,
        commandId: RIBBON_PHYSICS_SELECT_INTERACTION_COMMAND,
        commandInput: { interactionId: spec.id, ...(scope === "global" ? { scope: "global" } : {}) },
      };
    }),
    ...(scope === "global" ? [createFieldDriveItem, createMaskAntennaItem] : []),
  ];
}

// homeTab and viewTab extracted to ./ribbonTabViews.tsx

const definitionsTab: RibbonTabContent = {
  tabId: "definitions",
  groups: [
    {
      id: "definitions-model",
      title: "Definitions",
      tone: "neutral",
      actions: [
        { id: "definitions-parameters",  icon: icon(Binary),         label: "Parameters",  preview: true, disabled: true, iconColor: "text-muted-foreground", menu: menu("definitions-parameters", "Parameters", ["Add scalar", "Add vector", "Import table"]) },
        { id: "definitions-functions",   icon: icon(FunctionSquare), label: "Functions",   preview: true, disabled: true, iconColor: "text-muted-foreground" },
        { id: "definitions-coordinates", icon: icon(Ruler),          label: "Coordinates", preview: true, disabled: true, iconColor: "text-muted-foreground" },
      ],
    },
  ],
};

const geometryTab: RibbonTabContent = {
  tabId: "geometry",
  groups: [
    // ── Create Object / Shape ───────────────────────────────────────────────
    {
      id: "builder-create",
      title: "Create Object / Shape",
      subtitle: "Parametric primitives",
      tone: "authoring",
      actions: [
        { id: "geometry.add-box",          icon: icon(Box),      label: "Box",            iconColor: "text-emerald-400", splitButton: true, menu: menu("geometry-box", "Box primitive", ["Block", "Thin film", "Cuboid from bounds"]) },
        { id: "geometry.add-thin-film",    icon: icon(Box),      label: "Thin Film",      iconColor: "text-lime-300" },
        { id: "geometry.add-cylinder",     icon: icon(Cylinder), label: "Cylinder",       iconColor: "text-cyan-400" },
        { id: "geometry.add-sphere",       icon: icon(Circle),   label: "Sphere",         iconColor: "text-violet-400" },
        { id: "geometry.add-woodpile",     icon: icon(Layers3),  label: "Woodpile",       iconColor: "text-emerald-400" },
        { id: "geometry.add-ellipsoid",    icon: icon(Circle),   label: "Ellipsoid",      iconColor: "text-purple-300" },
        { id: "geometry.add-cone",         icon: icon(Triangle), label: "Cone",           iconColor: "text-yellow-300" },
        { id: "geometry.add-torus",        icon: icon(Disc),     label: "Torus",          iconColor: "text-sky-400" },
        { id: "geometry.add-polygon-prism", icon: icon(Hexagon), label: "Polygon Prism",  iconColor: "text-indigo-300" },
        { id: "geometry.import-stl",       icon: icon(Upload),   label: "Import STL…",    iconColor: "text-amber-300" },
      ],
    },
    // ── AC/DC · Microwave Antennas (optional physics module) ────────────────
    {
      id: "builder-acdc-antennas",
      title: "AC/DC · Antennas",
      subtitle: "Microwave conductors",
      tone: "authoring",
      actions: [
        { id: "geometry.add-microstrip-antenna", icon: icon(RadioTower), label: "Microstrip", iconColor: "text-rose-300" },
        { id: "geometry.add-cpw-antenna",  icon: icon(RadioTower), label: "CPW",          iconColor: "text-sky-400" },
      ],
    },
    // ── Boolean CSG ─────────────────────────────────────────────────────────
    {
      id: "builder-boolean",
      title: "Boolean",
      subtitle: "Compose object geometry",
      tone: "authoring",
      actions: [
        { id: "geometry.boolean-union",           icon: icon(Combine), label: "Union A ∪ B",     iconColor: "text-emerald-400" },
        { id: "geometry.boolean-subtract",        icon: icon(Minus),   label: "Subtract A − B",  iconColor: "text-amber-400" },
        { id: "geometry.boolean-intersect",       icon: icon(Blend),   label: "Intersect A ∩ B", iconColor: "text-cyan-400" },
        { id: "geometry.boolean-imprint-regions", icon: icon(Layers3), label: "Imprint Regions", iconColor: "text-violet-300" },
      ],
    },
    // ── Modify ──────────────────────────────────────────────────────────────
    {
      id: "builder-modify",
      title: "Modify",
      subtitle: "Duplicate, array & separate",
      tone: "authoring",
      actions: [
        { id: "geometry.duplicate-objects", icon: icon(Plus),     label: "Duplicate",       shortcut: "Ctrl+D", iconColor: "text-emerald-300" },
        { id: "geometry.apply-array-3d",    icon: icon(Grid3X3),  label: "Array 3D",        iconColor: "text-cyan-300" },
        { id: "geometry.split-by-plane",    icon: icon(Scissors), label: "Split by Plane",  iconColor: "text-amber-300" },
        { id: "geometry.extract-operand",   icon: icon(Columns2), label: "Extract Operand", iconColor: "text-sky-300" },
      ],
    },
    // â”€â”€ Transform â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€
    {
      id: "builder-transform",
      title: "Transform",
      subtitle: "Move / Rotate / Scale",
      tone: "authoring",
      actions: [
        { id: "builder-tool-move", commandId: "geometry.move-selected", icon: icon(Move), label: "Move", shortcut: "W", iconColor: C.blue },
        { id: "builder-tool-rotate", icon: icon(RotateCcw), label: "Rotate", shortcut: "E", disabled: true, tooltip: PROBLEM_IR_03_RIGID_TRANSFORM_REASON, iconColor: "text-green-400" },
        { id: "builder-tool-scale", icon: icon(Maximize2), label: "Scale", shortcut: "R", disabled: true, tooltip: PROBLEM_IR_03_RIGID_TRANSFORM_REASON, iconColor: "text-blue-400" },
      ],
    },
    // â”€â”€ Viewport â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€
    {
      id: "builder-viewport-mode",
      title: "Viewport",
      subtitle: "Interaction mode",
      tone: "neutral",
      actions: [
        { id: "builder-mode-camera",     icon: icon(Camera),       label: "Camera",     shortcut: "Q", preview: true, disabled: true, iconColor: "text-slate-300" },
        { id: "builder-mode-manipulate", icon: icon(MousePointer2),label: "Manipulate",               preview: true, disabled: true, iconColor: "text-orange-400" },
        { id: "builder-toggle-snap",     icon: icon(Magnet),       label: "Snap",       shortcut: "G", preview: true, disabled: true, iconColor: "text-slate-400" },
      ],
    },
    // ── Lifecycle ──────────────────────────────────────────────────────────
    {
      id: "builder-lifecycle",
      title: "Lifecycle",
      subtitle: "Realize & validate",
      tone: "neutral",
      actions: [
        {
          id: "builder-build-geometry",
          icon: icon(Hammer),
          label: "Realize Geometry",
          iconColor: "text-emerald-400",
          tooltip: "Realize committed scene geometry before meshing or simulation",
        },
        {
          id: "mesh.build-selected",
          icon: icon(Grid3X3),
          label: "Mesh Domain",
          iconColor: "text-amber-400",
          tooltip: "Build the shared FEM mesh for all participating objects and air. Selection identifies the policy to inspect.",
        },
        {
          id: "builder-validate",
          icon: icon(CheckCircle),
          label: "Validate",
          iconColor: "text-emerald-400",
          tooltip: "Validate committed scene geometry for overlaps and bounds",
        },
      ],
    },
    // â”€â”€ Focus â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€
    {
      id: "builder-focus",
      title: "Focus",
      subtitle: "Camera commands",
      tone: "neutral",
      actions: [
        { id: "geometry.focus-primitive", icon: icon(Focus), label: "Focus Selected", shortcut: "F",       iconColor: "text-slate-300" },
        { id: "builder-frame-all",      icon: icon(Maximize),label: "Frame All",      shortcut: "Shift+F", commandId: "viewport-3d.fit", iconColor: "text-slate-300" },
        { id: "builder-show-universe",  icon: icon(Eye),     label: "Show Universe", preview: true, disabled: true, iconColor: "text-cyan-400" },
      ],
    },
  ],
};

function buildMaterialsMorePresetsMenu(): RibbonMenuNode[] {
  const nodes: RibbonMenuNode[] = [];
  for (const category of MAGNETIZATION_TEXTURE_CATEGORIES) {
    if (category.id === "all") continue;
    nodes.push({
      type: "label",
      id: `mat-texture-more:cat:${category.id}`,
      label: category.label,
    });
    const presetsInCategory = MAGNETIZATION_TEXTURE_PRESETS.filter(
      (preset) => preset.category === category.id,
    );
    for (const preset of presetsInCategory) {
      const slug =
        preset.id === "random"
          ? "random-seeded"
          : preset.id.replaceAll("_", "-");
      nodes.push({
        type: "item",
        id: `mat-texture-more:item:${preset.id}`,
        label: preset.label,
        commandId: `magnetization-texture.assign-${slug}`,
      });
    }
    nodes.push({
      type: "separator",
      id: `mat-texture-more:sep:${category.id}`,
    });
  }
  nodes.push({
    type: "item",
    id: "mat-texture-more:load-field-file",
    label: "Load from field file…",
    commandId: "magnetization-texture.activate-load-file",
  });
  return nodes;
}

const materialsTab: RibbonTabContent = {
  tabId: "materials",
  groups: [
    {
      id: "materials-core",
      title: "Ferromagnet",
      subtitle: "materials",
      tone: "authoring",
      actions: [
        { id: "mat-params", icon: icon(FlaskConical), label: "Parameters", preview: true, disabled: true, iconColor: "text-emerald-400", menu: menu("materials-params", "Material parameters", ["Ms", "Aex", "alpha", "gamma", "initial m"]) },
        { id: "mat-dmi",    icon: icon(Sparkles),     label: "Add DMI",    preview: true, disabled: true, iconColor: "text-violet-400", menu: radioMenu("materials-dmi", "DMI type", "none", [["none", "None"], ["bulk", "Bulk"], ["interfacial", "Interfacial"]]) },
        { id: "mat-ku",     icon: icon(Binary),       label: "Add Ku",     preview: true, disabled: true, iconColor: "text-rose-400",   menu: menu("materials-anisotropy", "Anisotropy", ["Uniaxial", "Cubic", "Surface anisotropy"]) },
      ],
    },
    {
      id: "materials-magnetization",
      title: "Magnetic Texture",
      subtitle: "initial state",
      tone: "authoring",
      actions: [
        {
          id: "mat-texture-inspector",
          commandId: RIBBON_INSPECTOR_OPEN_MAGNETIC_TEXTURE_COMMAND,
          icon: icon(Eye),
          label: "Inspector",
          iconColor: "var(--fm-hue-material)",
          tooltip: "Open Magnetic Texture Inspector for the active Target object",
        },
        { id: "magnetization-texture.assign-uniform", icon: icon(Magnet), label: "Uniform", iconColor: "var(--fm-hue-material)" },
        { id: "magnetization-texture.assign-random-seeded", icon: icon(Sparkles), label: "Random", iconColor: "var(--fm-hue-material)" },
        { id: "magnetization-texture.assign-vortex", icon: icon(Circle), label: "Vortex", iconColor: "var(--fm-hue-material)" },
        { id: "magnetization-texture.assign-bloch-skyrmion", icon: icon(Disc), label: "Bloch Sky", iconColor: "var(--fm-hue-material)" },
        { id: "magnetization-texture.assign-neel-skyrmion", icon: icon(Disc), label: "Néel Sky", iconColor: "var(--fm-hue-material)" },
        {
          id: "mat-texture-more",
          icon: icon(Layers3),
          label: "More Presets",
          iconColor: "var(--fm-hue-material)",
          menu: buildMaterialsMorePresetsMenu(),
        },
      ],
    },
    {
      id: "materials-transform",
      title: "Texture Transform",
      subtitle: "orientation",
      tone: "neutral",
      actions: [
        {
          id: "mat-transform-scope",
          icon: icon(Target),
          label: "Scope",
          iconColor: "var(--fm-hue-material)",
          menu: [
            {
              type: "radio-group",
              id: "mat-transform:scope",
              label: "Transform scope",
              value: "object",
              items: [
                {
                  value: "object",
                  label: "Object transform",
                  commandId: "magnetization-texture.scope-object",
                },
                {
                  value: "texture",
                  label: "Texture transform",
                  commandId: "magnetization-texture.scope-texture",
                },
              ],
            },
          ],
        },
        {
          id: "mat-transform-tool",
          icon: icon(Move3D),
          label: "Tool",
          iconColor: "var(--fm-hue-material)",
          menu: [
            {
              type: "radio-group",
              id: "mat-transform:tool",
              label: "Transform tool",
              value: "translate",
              items: [
                {
                  value: "view",
                  label: "View (Q)",
                  commandId: "magnetization-texture.gizmo-mode-view",
                },
                {
                  value: "translate",
                  label: "Move / Translate (W)",
                  commandId: "magnetization-texture.gizmo-mode-translate",
                },
                {
                  value: "rotate",
                  label: "Rotate (E)",
                  commandId: "magnetization-texture.gizmo-mode-rotate",
                },
                {
                  value: "scale",
                  label: "Scale (R)",
                  commandId: "magnetization-texture.gizmo-mode-scale",
                },
              ],
            },
          ],
        },
        {
          id: "magnetization-texture.fit-characteristic-size",
          icon: icon(Maximize2),
          label: "Fit Size",
          iconColor: "var(--fm-hue-material)",
        },
        {
          id: "magnetization-texture.reset-transform",
          icon: icon(RotateCcw),
          label: "Reset",
          iconColor: "var(--fm-hue-material)",
        },
      ],
    },
  ],
};

const physicsTab: RibbonTabContent = {
  tabId: "physics",
  groups: [
    {
      id: "physics-core",
      title: "Core Terms",
      subtitle: "interactions",
      tone: "neutral",
      actions: [
        { id: "physics-interactions", icon: icon(Magnet), label: "Add Physics", iconColor: "text-violet-400", menu: physicsInteractionMenu("unknown") },
        { id: "physics-global", icon: icon(Cog),    label: "Global Physics", disabled: false, iconColor: "text-sky-400" },
      ],
    },
    {
      id: "physics-add",
      title: "Optional Terms",
      subtitle: "add physics",
      tone: "compose",
      actions: [
        {
          id: addAbsorbingBoundaryCommand.id,
          icon: icon(Waves),
          label: "Add ABL",
          iconColor: "text-teal-400",
          commandId: addAbsorbingBoundaryCommand.id,
          tooltip: "Add or open the selected magnetic object's absorbing boundary",
        },
        {
          id: "physics-add-frozen-spins",
          icon: icon(Magnet),
          label: "Frozen Spins",
          commandId: RIBBON_PHYSICS_CREATE_FROZEN_SPINS_COMMAND,
          iconColor: "text-amber-400",
          tooltip: "Freeze the selected ferromagnet or region",
        },
        { id: "physics-add-dmi", icon: icon(Sparkles), label: "DMI",         preview: true, disabled: true, iconColor: "text-cyan-400",  menu: radioMenu("physics-dmi-type", "DMI type", "bulk", [["bulk", "Bulk DMI"], ["interfacial", "Interfacial DMI"]]) },
        { id: "physics-add-ku",  icon: icon(Binary),   label: "Uniaxial Ku", preview: true, disabled: true, iconColor: "text-rose-400" },
      ],
    },
    {
      id: "physics-mechanics",
      title: "Mechanics & Acoustics",
      subtitle: "BCs & drives",
      tone: "compose",
      actions: [
        {
          id: "physics-add-mechanical-bc",
          icon: icon(SlidersHorizontal),
          label: "Mechanical BC",
          iconColor: "text-emerald-400",
          commandId: RIBBON_PHYSICS_CREATE_MECHANICAL_BC_COMMAND,
          splitButton: true,
          tooltip: "Add a mechanical boundary condition (clamped, Dirichlet, traction, roller, periodic, Robin damper, PML)",
          menu: [
            { type: "label", id: "physics-mech-bc:label", label: "Mechanical Boundary Condition" },
            {
              type: "item",
              id: "physics-mech-bc:clamped",
              label: "Clamped (u = 0)",
              commandId: RIBBON_PHYSICS_CREATE_MECHANICAL_BC_COMMAND,
              commandInput: { kind: "clamped" },
            },
            {
              type: "item",
              id: "physics-mech-bc:prescribed_displacement",
              label: "Prescribed Displacement (Dirichlet)",
              commandId: RIBBON_PHYSICS_CREATE_MECHANICAL_BC_COMMAND,
              commandInput: { kind: "prescribed_displacement" },
            },
            {
              type: "item",
              id: "physics-mech-bc:prescribed_traction",
              label: "Prescribed Traction (Neumann)",
              commandId: RIBBON_PHYSICS_CREATE_MECHANICAL_BC_COMMAND,
              commandInput: { kind: "prescribed_traction" },
            },
            {
              type: "item",
              id: "physics-mech-bc:roller_symmetry",
              label: "Roller Symmetry (u·n = 0)",
              commandId: RIBBON_PHYSICS_CREATE_MECHANICAL_BC_COMMAND,
              commandInput: { kind: "roller_symmetry" },
            },
            {
              type: "item",
              id: "physics-mech-bc:periodic",
              label: "Periodic Pair",
              commandId: RIBBON_PHYSICS_CREATE_MECHANICAL_BC_COMMAND,
              commandInput: { kind: "periodic" },
            },
            {
              type: "item",
              id: "physics-mech-bc:lysmer_kuhlemeyer",
              label: "Lysmer-Kuhlemeyer (Robin Damper)",
              commandId: RIBBON_PHYSICS_CREATE_MECHANICAL_BC_COMMAND,
              commandInput: { kind: "lysmer_kuhlemeyer" },
            },
            {
              type: "item",
              id: "physics-mech-bc:ade_cfs_pml",
              label: "ADE-CFS PML Absorber",
              commandId: RIBBON_PHYSICS_CREATE_MECHANICAL_BC_COMMAND,
              commandInput: { kind: "ade_cfs_pml" },
            },
            {
              type: "item",
              id: "physics-mech-bc:traction_free",
              label: "Traction-Free Surface",
              commandId: RIBBON_PHYSICS_CREATE_MECHANICAL_BC_COMMAND,
              commandInput: { kind: "traction_free" },
            },
          ],
        },
        {
          id: "physics-add-acoustic-drive",
          icon: icon(Waves),
          label: "Acoustic Drive",
          iconColor: "text-cyan-400",
          commandId: RIBBON_PHYSICS_CREATE_ACOUSTIC_DRIVE_COMMAND,
          splitButton: true,
          tooltip: "Add an external acoustic or optoacoustic drive (IDT SAW, picosecond laser, harmonic traction)",
          menu: [
            { type: "label", id: "physics-acoustic-drive:label", label: "Acoustic / Optoacoustic Drive" },
            {
              type: "item",
              id: "physics-acoustic-drive:idt_surface_traction",
              label: "IDT Surface Traction (SAW)",
              commandId: RIBBON_PHYSICS_CREATE_ACOUSTIC_DRIVE_COMMAND,
              commandInput: { kind: "idt_surface_traction" },
            },
            {
              type: "item",
              id: "physics-acoustic-drive:picosecond_laser_strain",
              label: "Picosecond Laser Strain Pulse",
              commandId: RIBBON_PHYSICS_CREATE_ACOUSTIC_DRIVE_COMMAND,
              commandInput: { kind: "picosecond_laser_strain" },
            },
            {
              type: "item",
              id: "physics-acoustic-drive:harmonic_surface_traction",
              label: "Harmonic Surface Traction Phasor",
              commandId: RIBBON_PHYSICS_CREATE_ACOUSTIC_DRIVE_COMMAND,
              commandInput: { kind: "harmonic_surface_traction" },
            },
          ],
        },
        {
          id: "physics-add-electric-bc",
          icon: icon(Zap),
          label: "Electric BC",
          iconColor: "text-amber-400",
          commandId: RIBBON_PHYSICS_CREATE_ELECTRIC_BC_COMMAND,
          splitButton: true,
          tooltip: "Add a piezoelectric electric boundary condition (grounded, open-circuit, Dirichlet V, floating electrode, IDT voltage)",
          menu: [
            { type: "label", id: "physics-electric-bc:label", label: "Electric Boundary Condition" },
            {
              type: "item",
              id: "physics-electric-bc:grounded",
              label: "Grounded Electrode (φ_e = 0)",
              commandId: RIBBON_PHYSICS_CREATE_ELECTRIC_BC_COMMAND,
              commandInput: { kind: "grounded" },
            },
            {
              type: "item",
              id: "physics-electric-bc:open_circuit",
              label: "Open Circuit (D · n = 0)",
              commandId: RIBBON_PHYSICS_CREATE_ELECTRIC_BC_COMMAND,
              commandInput: { kind: "open_circuit" },
            },
            {
              type: "item",
              id: "physics-electric-bc:dirichlet_potential",
              label: "Dirichlet Potential (φ_e = V)",
              commandId: RIBBON_PHYSICS_CREATE_ELECTRIC_BC_COMMAND,
              commandInput: { kind: "dirichlet_potential" },
            },
            {
              type: "item",
              id: "physics-electric-bc:floating_electrode",
              label: "Floating Electrode (Q₀)",
              commandId: RIBBON_PHYSICS_CREATE_ELECTRIC_BC_COMMAND,
              commandInput: { kind: "floating_electrode" },
            },
            {
              type: "item",
              id: "physics-electric-bc:idt_voltage_drive",
              label: "IDT Alternating-Finger Voltage Drive",
              commandId: RIBBON_PHYSICS_CREATE_ELECTRIC_BC_COMMAND,
              commandInput: { kind: "idt_voltage_drive" },
            },
          ],
        },
        {
          id: "physics-add-mechanical-interface",
          icon: icon(Combine),
          label: "Slip Interface",
          iconColor: "text-violet-400",
          commandId: RIBBON_PHYSICS_CREATE_MECHANICAL_INTERFACE_COMMAND,
          commandInput: { kind: "schoenberg_linear_slip" },
          tooltip: "Add a compliant Schoenberg linear-slip interface (K_if, D_if) between two elastic objects",
        },
      ],
    },
    {
      id: "rf-sources",
      title: "RF / Antennas",
      subtitle: "sources",
      actions: [
        { id: "manage-rf", icon: icon(RadioTower), label: "RF Sources", preview: true, disabled: true, iconColor: "text-cyan-400", menu: menu("physics-rf", "RF source", ["Add microstrip", "Add CPW", "List sources"]) },
      ],
    },
  ],
};

const meshTab: RibbonTabContent = {
  tabId: "mesh",
  groups: [
    {
      id: "build",
      title: "Build",
      subtitle: "mesh",
      tone: "compute",
      actions: [
        { id: "grid.build-fdm", icon: icon(Grid3X3), label: "Build Grid", accent: true, iconColor: C.green, tooltip: "Rebuild the structured FDM grid from the committed scene" },
        { id: "mesh.build-selected", icon: icon(RefreshCw),  label: "Build",      accent: true, splitButton: true, iconColor: C.green, menu: [...statusMenu("mesh-build-status", "Mesh state", "Not built", "warning"), separator("mesh-build-sep"), ...menu("mesh-build", "Build scope", ["Shared domain from selection", "Shared solver mesh"])] },
        { id: "mesh.build-shared-domain", icon: icon(Zap),   label: "Build All",  splitButton: true, iconColor: C.yellow, menu: menu("mesh-build-all", "Build all", ["FEM shared domain", "Quality report"]) },
        { id: "mesh-stats",     icon: icon(BarChart3),  label: "Statistics",               iconColor: C.peach },
      ],
    },
    {
      id: "size",
      title: "Size",
      subtitle: "controls",
      tone: "neutral",
      actions: [
        { id: "mesh.edge", icon: icon(Spline), label: "Edge", iconColor: C.teal, tooltip: "Select CAD edges across the scene and refine their neighborhoods" },
        { id: "element-size", icon: icon(Ruler),    label: "Element Size", menu: menu("mesh-size", "Size controls", ["Maximum element", "Minimum element", "Growth rate", "Curvature factor", "Narrow regions"]) },
        { id: "transitions",  icon: icon(Columns2), label: "Transitions", disabled: true, iconColor: C.sapphire, menu: menu("mesh-transition", "Transitions", ["Interface refinement", "Boundary layer", "Element grading"]) },
      ],
    },
    {
      id: "method",
      title: "Method",
      subtitle: "quality",
      tone: "neutral",
      actions: [
        { id: "mesher",  icon: icon(Hexagon),    label: "Mesher",  disabled: true, iconColor: C.teal, menu: radioMenu("mesh-method", "Mesher", "auto", [["auto", "Auto"], ["fdm", "FDM structured"], ["tet", "Tetrahedral"], ["external", "External import"]]) },
        { id: "quality", icon: icon(ListChecks), label: "Quality", iconColor: C.green },
      ],
    },
    {
      id: "mesh-view",
      title: "View",
      subtitle: "inspect",
      tone: "neutral",
      actions: [
        { id: "mesh-inspector", icon: icon(Eye),       label: "Inspector", iconColor: C.blue, menu: menu("mesh-inspector", "Inspect", ["Element quality", "Subdomains", "Interfaces", "Airbox", "Build log"]) },
        { id: "mesh-3d",        icon: icon(Grid3X3),   label: "3D View",   commandId: "viewport-3d.open", iconColor: C.sky },
        { id: "mesh-pipeline",  icon: icon(ListChecks),label: "Pipeline",  iconColor: C.lavender },
      ],
    },
  ],
};

const studyTab: RibbonTabContent = {
  tabId: "study",
  groups: [
    {
      id: "navigate",
      title: "Study",
      subtitle: "setup",
      tone: "authoring",
      actions: [
        { id: "study-overview", icon: icon(Cog),        label: "Overview", commandId: "study.open-overview", menu: menu("study-overview", "Study", ["Execution intent", "Backend request", "Stage pipeline", "Provenance"]) },
        { id: "study-stages",   icon: icon(ListChecks), label: "Stages",   commandId: "study.open-stages", iconColor: C.blue },
      ],
    },
    {
      id: "add-stage",
      title: "Add Stage",
      subtitle: "pipeline",
      tone: "authoring",
      actions: [
        { id: "study.add-relax-stage", icon: icon(Play), label: "Relax", iconColor: "text-emerald-400", splitButton: true, menu: menu("study-relax",  "Relax stage",      ["Overdamped relax", "LLG relax", "Minimizer", "Stop criteria"]) },
        { id: "study.add-field-drive-stage", icon: icon(RadioTower), label: "Field Drive", iconColor: "text-cyan-400", splitButton: true, menu: menu("study-antenna-stage", "Add prescribed field drive (not a conductor solve)", ["Global or regional target", "Sinc waveform", "Waveform FFT", "Stage activation"]) },
        { id: "study.add-table-autosave-stage", icon: icon(Activity), label: "Table", iconColor: "text-blue-300", splitButton: true, menu: menu("study-table-autosave-stage", "Table autosave instruction", ["ON or OFF", "t_sampling", "Table quantities", "FFT clock diagnostics"]) },
        { id: "study.add-autosave-stage", icon: icon(Save), label: "Autosave", iconColor: "text-lime-300", splitButton: true, menu: menu("study-autosave-stage", "Autosave instruction", ["Enable quantity", "Disable quantity", "Clear all outputs", "Independent cadence"]) },
        { id: "study.add-fft-response-stage", icon: icon(FunctionSquare), label: "FFT", iconColor: "text-violet-300", splitButton: true, menu: menu("study-fft-response-stage", "Response FFT instruction", ["ON or OFF", "Response component", "Window and detrend", "Effective dt and df"]) },
        { id: "study.add-run-stage",   icon: icon(Zap),  label: "Run",   iconColor: "text-yellow-400",  splitButton: true, menu: menu("study-run-stage", "Run stage",  ["Advance full LLG", "Until time", "No implicit autosave", "No implicit analysis"]) },
        { id: "study.add-hysteresis-stage", icon: icon(BarChart3), label: "Hysteresis", iconColor: "text-pink-400" },
        { id: "study.add-eigenmodes-stage", icon: icon(Sigma), label: "Eigenmodes", iconColor: "text-violet-400" },
        { id: "study.add-frequency-response-stage", icon: icon(Activity), label: "Frequency", iconColor: "text-sky-400" },
        { id: "study.add-save-state-stage", icon: icon(Save), label: "Save State", iconColor: "text-lime-300" },
        { id: "study.add-sweep-loop-stage", icon: icon(Repeat), label: "Sweep Loop", iconColor: "text-cyan-400" },
      ],
    },
    {
      id: "study-composite",
      title: "Composite",
      subtitle: "multi-stage",
      tone: "compose",
      actions: [
        { id: "study-sweep-relax",    icon: icon(BarChart3), label: "Sweep+Relax",   preview: true, disabled: true, iconColor: "text-violet-400" },
        { id: "study-sweep-snap",     icon: icon(Camera),    label: "Sweep+Snap",    preview: true, disabled: true, iconColor: "text-sky-400" },
        { id: "study-relax-run",      icon: icon(Play),      label: "Relax → Run",     preview: true, disabled: true, iconColor: "text-emerald-400" },
        { id: "study-relax-eigen",    icon: icon(Sigma),     label: "Relax → Eigen", preview: true, iconColor: "text-amber-400",  disabled: true },
        { id: "study-param-sweep",    icon: icon(BarChart3), label: "Param Sweep",   preview: true, disabled: true, iconColor: "text-cyan-400" },
        { id: "study-current-sweep",  icon: icon(Zap),       label: "Current Sweep", preview: true, disabled: true, iconColor: "text-yellow-400" },
      ],
    },
    {
      id: "study-selection",
      title: "Selection",
      subtitle: "manage stages",
      tone: "selection",
      actions: [
        { id: "study-duplicate", icon: icon(Columns2), label: "Duplicate",      preview: true, iconColor: "text-sky-400",     disabled: true },
        { id: "study.remove-selected-stage", icon: icon(Trash2), label: "Remove", iconColor: "text-red-400" },
        { id: "study-toggle",    icon: icon(Eye),      label: "Enable/Disable", preview: true, iconColor: "text-amber-400",   disabled: true },
      ],
    },
    {
      id: "builder-sync",
      title: "Sync",
      subtitle: "script",
      tone: "sync",
      actions: [
        {
          id: "study-sync",
          icon: icon(RefreshCw),
          label: "Sync Script",
          commandId: "workspace.script-view",
          splitButton: true,
          iconColor: "text-emerald-400",
          tooltip: "Open Script Editor or run bidirectional script synchronization actions",
          menu: [
            { type: "label", id: "study-sync:label", label: "Sync" },
            {
              type: "item",
              id: "study-sync:open",
              label: "Open Script Editor",
              commandId: "workspace.script-view",
            },
            {
              type: "item",
              id: "study-sync:diff",
              label: "Review diff",
              commandId: "script-editor.toggle-diff",
            },
            {
              type: "item",
              id: "study-sync:apply",
              label: "Apply to model",
              shortcut: "Ctrl+Enter",
              commandId: "script-editor.apply",
            },
            {
              type: "item",
              id: "study-sync:save",
              label: "Save script",
              shortcut: "Ctrl+S",
              commandId: "script-editor.save",
            },
            {
              type: "item",
              id: "study-sync:export",
              label: "Export canonical script",
              commandId: "workspace.export-python",
            },
          ],
        },
      ],
    },
    {
      id: "control",
      title: "Control",
      subtitle: "runtime",
      tone: "compute",
      actions: [
        { id: "study.compute-fields", icon: icon(Activity), label: "Compute Fields", iconColor: C.sapphire, tooltip: "Compute Fields: materialize field quantities for the current magnetization without running the study" },
        { id: "study.compute-energies", icon: icon(Sigma), label: "Compute Energies", iconColor: C.lavender, tooltip: "Compute Energies: evaluate energy terms for the current magnetization without running the study" },
        { id: "study.prepare-live", icon: icon(Layers3), label: "Prepare", iconColor: C.blue, tooltip: "Materialize the current Live scene preparation receipt without starting the solver" },
        { id: "study.build-and-run", icon: icon(Zap), label: "Build + Study", iconColor: C.green, tooltip: "Build the saved model's domain and start the whole Study after verifying its publication." },
        { id: "study.cancel-build-and-run", icon: icon(Square), label: "Cancel Build + Study", iconColor: C.red },
        { id: "study.run",   icon: icon(Play,        { fill: "currentColor" }), label: "Compute", shortcut: "F5", accent: true, iconColor: C.green, tooltip: "Compute Study: run the study stages on the solver (same as Study > Compute Study, F5)" },
        { id: "study.pause", icon: icon(Pause,       { fill: "currentColor" }), label: "Pause",                  iconColor: C.yellow },
        { id: "study.resume",icon: icon(Play,        { fill: "currentColor" }), label: "Resume",                 iconColor: C.green },
        { id: "study.save-checkpoint", icon: icon(Save), label: "Save Checkpoint", iconColor: C.blue },
        { id: "study.restore-checkpoint", icon: icon(RotateCcw), label: "Restore", iconColor: C.lavender },
        { id: "study.import-state", icon: icon(Upload), label: "Restore Runtime State", iconColor: C.lavender },
        { id: "study.export-state", icon: icon(Download), label: "Export State", commandId: "study.export-state", iconColor: C.sapphire },
        { id: "study.discard-paused-state", icon: icon(Scissors), label: "Discard", iconColor: C.red },
        { id: "study.stop",  icon: icon(Square,      { fill: "currentColor" }), label: "Stop",                   iconColor: C.red },
        { id: "study.skip",  icon: icon(SkipForward),                           label: "Skip stage",              iconColor: C.peach },
      ],
    },
  ],
};

const resultsTab: RibbonTabContent = {
  tabId: "results",
  groups: [
    {
      id: "results-analyze",
      title: "Analyze",
      subtitle: "studio",
      tone: "compose",
      actions: [
        {
          id: "results-open-analyze",
          icon: icon(Sparkles),
          label: "Open in Analyze",
          commandId: RIBBON_RESULTS_OPEN_ANALYZE_COMMAND,
          iconColor: C.mauve,
          size: "large",
          splitButton: true,
          tooltip: "Open the active study, saved run, or folder in Mauve Analyze Studio",
          menu: [
            { type: "label", id: "results-open-analyze:label", label: "Analyze Studio" },
            {
              type: "item",
              id: "results-open-analyze:studio",
              label: "Open Analyze Studio",
              commandId: RIBBON_RESULTS_OPEN_ANALYZE_COMMAND,
            },
            {
              type: "item",
              id: "results-open-analyze:postprocess",
              label: "Postprocess .zarr / .h5",
              commandId: RIBBON_RESULTS_OPEN_POSTPROCESS_COMMAND,
            },
            {
              type: "item",
              id: "results-open-analyze:folder-batch",
              label: "Open Folder / Batch",
              commandId: RIBBON_RESULTS_OPEN_FOLDER_BATCH_COMMAND,
            },
          ],
        },
        {
          id: "results-postprocess",
          icon: icon(SlidersHorizontal),
          label: "Postprocess .zarr / .h5",
          commandId: RIBBON_RESULTS_OPEN_POSTPROCESS_COMMAND,
          iconColor: C.lavender,
          tooltip: "Launch trajectory FFT, dispersion S(k,f), STFT, and core tracking for .zarr / .h5 files",
        },
        {
          id: "results-open-folder-batch",
          icon: icon(FolderOpen),
          label: "Open Folder / Batch",
          commandId: RIBBON_RESULTS_OPEN_FOLDER_BATCH_COMMAND,
          iconColor: C.teal,
          tooltip: "Browse and open a single FDM/FEM simulation folder or multi-run sweep directory",
        },
      ],
    },
    {
      id: "results-compare",
      title: "Compare",
      subtitle: "runs · modes",
      tone: "selection",
      actions: [
        {
          id: "results-compare-runs",
          icon: icon(Layers3),
          label: "Compare Runs",
          commandId: RIBBON_RESULTS_COMPARE_RUNS_COMMAND,
          iconColor: C.blue,
          tooltip: "Pin up to 4 runs or folders for side-by-side comparison in Analyze Studio",
        },
        {
          id: "results-compare-modes-ab",
          icon: icon(Columns2),
          label: "Mode A vs B",
          commandId: RIBBON_RESULTS_COMPARE_MODES_AB_COMMAND,
          iconColor: C.mauve,
          tooltip: "Compare two spatial eigenmodes or response fields side by side in Analyze Studio",
        },
      ],
    },
    {
      id: "results-layout",
      title: "Layout",
      subtitle: "analyze surface",
      tone: "compute",
      actions: [
        {
          id: "results-layout-charts",
          icon: icon(BarChart3),
          label: "Charts",
          commandId: RIBBON_RESULTS_LAYOUT_CHARTS_COMMAND,
          iconColor: C.sky,
          tooltip: "Show Analyze Studio charts surface",
        },
        {
          id: "results-layout-2d",
          icon: icon(Grid3X3),
          label: "Analyze 2D",
          commandId: RIBBON_RESULTS_LAYOUT_2D_COMMAND,
          iconColor: C.teal,
          tooltip: "Show 2D spatial mode / field slice surface inside Analyze Studio",
        },
        {
          id: "results-layout-3d",
          icon: icon(Box),
          label: "Analyze 3D",
          commandId: RIBBON_RESULTS_LAYOUT_3D_COMMAND,
          iconColor: C.mauve,
          tooltip: "Show Canvas2D 3D spatial mode / field surface inside Analyze Studio",
        },
        {
          id: "results-layout-split-2d",
          icon: icon(Columns2),
          label: "Split +2D",
          commandId: RIBBON_RESULTS_LAYOUT_SPLIT_2D_COMMAND,
          iconColor: C.teal,
          tooltip: "Split Analyze Studio between active physics charts and Analyze 2D",
        },
        {
          id: "results-layout-split-3d",
          icon: icon(Move3D),
          label: "Split +3D",
          commandId: RIBBON_RESULTS_LAYOUT_SPLIT_3D_COMMAND,
          iconColor: C.lavender,
          tooltip: "Split Analyze Studio between active physics charts and Analyze 3D",
        },
      ],
    },
    {
      id: "results-export",
      title: "Export",
      subtitle: "publication",
      tone: "sync",
      actions: [
        {
          id: "results-export-figure",
          icon: icon(Camera),
          label: "Publication Figure",
          commandId: RIBBON_RESULTS_EXPORT_FIGURE_COMMAND,
          iconColor: C.peach,
          tooltip: "Export a publication-ready SVG / PNG figure from Analyze Studio",
        },
        {
          id: "results-copy-python",
          icon: icon(FunctionSquare),
          label: "Copy Python",
          commandId: RIBBON_RESULTS_COPY_PYTHON_COMMAND,
          iconColor: C.green,
          tooltip: "Copy a reproducible Python analysis script for the active source",
        },
        {
          id: "results-export-data",
          icon: icon(Download),
          label: "Export Data",
          commandId: RIBBON_RESULTS_EXPORT_DATA_COMMAND,
          iconColor: C.blue,
          tooltip: "Export curves, spectra, mode data, or provenance metadata",
        },
      ],
    },
  ],
};

const automationTab: RibbonTabContent = {
  tabId: "automation",
  groups: [
    {
      id: "automation-sync",
      title: "Automation",
      subtitle: "round trip",
      tone: "sync",
      actions: [
        {
          id: "automation-sync-script",
          icon: icon(RefreshCw),
          label: "Sync Script",
          commandId: "workspace.script-view",
          splitButton: true,
          iconColor: "text-emerald-400",
          tooltip: "Open Script Editor or run bidirectional script synchronization actions",
          menu: [
            { type: "label", id: "automation-sync:label", label: "Sync" },
            {
              type: "item",
              id: "automation-sync:open",
              label: "Open Script Editor",
              commandId: "workspace.script-view",
            },
            {
              type: "item",
              id: "automation-sync:diff",
              label: "Review diff",
              commandId: "script-editor.toggle-diff",
            },
            {
              type: "item",
              id: "automation-sync:apply",
              label: "Apply to model",
              shortcut: "Ctrl+Enter",
              commandId: "script-editor.apply",
            },
            {
              type: "item",
              id: "automation-sync:save",
              label: "Save script",
              shortcut: "Ctrl+S",
              commandId: "script-editor.save",
            },
            {
              type: "item",
              id: "automation-sync:export",
              label: "Export canonical script",
              commandId: "workspace.export-python",
            },
          ],
        },
      ],
    },
  ],
};

type RibbonSessionStatus = {
  capabilities?: Pick<LiveStatusResource["capabilities"], "active_lane">;
  domain: Pick<LiveStatusResource["domain"], "discretization">;
  resources: Pick<
    LiveStatusResource["resources"],
    "field_revision" | "fields_revision" | "scene_revision"
  > & Partial<
    Pick<
      LiveStatusResource["resources"],
      "domain_generation_id" | "mesh_revision" | "topology_revision"
    >
  >;
};

export interface RibbonActiveAnalyzeModuleContext {
  readonly id: AnalyzeModuleId;
  readonly label: string;
  readonly commands: readonly CommandContribution[];
}

export interface RibbonBuildContext {
  /** Mode or response field currently shown as the viewport quantity, if any. */
  activeAnalysisField?: { fieldId: string; label: string } | null;
  /** Active Mauve Analyze Studio plugin commands surfaced when in Analyze. */
  activeAnalyzeModule?: RibbonActiveAnalyzeModuleContext | null;
  /** True when the main viewport is currently displaying Analyze Studio (`analysis-plots`). */
  isAnalyzeViewportActive?: boolean;
  api?: { visualization: RibbonVisualizationApi };
  commandContext?: CommandContext;
  commandFeedback?: readonly CommandFeedbackNotice[];
  commandQueue?: CommandQueueStatusResource | null;
  fdmMultilayerLayout?: FdmMultilayerLayoutResource | null;
  fieldCatalog?: FieldCatalogResource | null;
  quantityCatalog?: QuantityCatalogResource | null;
  commands?: CommandRegistry;
  meshBuildCurrent?: MeshActiveBuildResource | null;
  meshBuildLatest?: MeshLastSuccessfulBuildResource | null;
  meshCapabilities?: MeshCapabilitiesResource | null;
  meshManifest?: MeshSharedDomainManifestResource | null;
  meshSemantics?: MeshSemanticsResource | null;
  meshSummary?: MeshSummaryResource | null;
  resources?: RibbonResourceInvalidator;
  scene?: SceneResource | null;
  selection: Selection;
  sessionStatus?: RibbonSessionStatus | null;
  sceneObjectIds?: ReadonlySet<string>;
  selectedMeshPart?: VisualizationMeshPartLike | null;
  visualization: ObjectVisualizationController;
  visualizationSnapshot: ObjectVisualizationSnapshot;
  visualizationState?: VisualizationStateResource | null;
}

type RibbonDiscretization = "fdm" | "fem" | "unknown";

function ribbonDiscretization(context: RibbonBuildContext): RibbonDiscretization {
  // Older embedders built ribbon content without passing session status. Keep
  // those pure view tests/renderers on the FEM-compatible static catalog; the
  // live RibbonModule always passes an explicit resource result (including
  // null while unresolved), which then fails closed below.
  if (context.sessionStatus === undefined) return "fem";
  if (context.sessionStatus === null) return "unknown";
  return resolveSessionDiscretization(context.sessionStatus) ?? "unknown";
}

function buildGeometryTabContent(
  content: RibbonTabContent,
  context: RibbonBuildContext,
): RibbonTabContent {
  const discretization = ribbonDiscretization(context);
  const baseGroups =
    discretization === "fem"
      ? content.groups
      : content.groups.map((group) =>
          group.id === "builder-lifecycle"
            ? {
                ...group,
                // `mesh.build-selected` submits an object_mesh FEM command. Keep
                // it out of FDM and unresolved sessions instead of relabelling it.
                actions: group.actions.filter(
                  (action) => action.id !== "mesh.build-selected",
                ),
              }
            : group,
        );

  return {
    ...content,
    groups: baseGroups,
  };
}

function buildMaterialsTabContent(
  content: RibbonTabContent,
  context?: RibbonBuildContext,
): RibbonTabContent {
  const uiState = getTextureInspectorUiSnapshot();
  const sceneObjects = context
    ? extractRibbonSceneObjects(context.scene, context.commandContext)
    : [];
  const targetContext = context
    ? resolveMaterialsTargetContext({
        sceneObjects,
        selection: context.selection,
      })
    : null;
  const targetLabel = targetContext?.targetLabel ?? null;
  const targetObject = targetContext?.targetObject ?? null;

  const updatedGroups = content.groups.map((group) => {
    if (group.id === "materials-magnetization") {
      return {
        ...group,
        subtitle: targetLabel ? `applies to ${targetLabel}` : "initial state",
        actions: group.actions.map((action) => {
          if (action.id === "mat-texture-inspector") {
            return {
              ...action,
              active: context?.selection?.kind === "object.magnetic-texture",
              commandId: RIBBON_INSPECTOR_OPEN_MAGNETIC_TEXTURE_COMMAND,
              commandInput: targetObject
                ? openMagneticTextureInspectorCommandInput({
                    objectId: targetObject.id,
                    objectLabel: targetObject.label,
                    objectRole: targetObject.role,
                  })
                : undefined,
              tooltip: targetLabel
                ? `Open Magnetic Texture Inspector for ${targetLabel}`
                : "Open Magnetic Texture Inspector for a magnetic object",
            };
          }
          if (action.id.startsWith("magnetization-texture.assign-")) {
            return {
              ...action,
              tooltip: targetLabel
                ? `Apply ${action.label} magnetization immediately to ${targetLabel} (supports Undo)`
                : `Select a magnetic object in Target to apply ${action.label} magnetization`,
            };
          }
          if (action.id === "mat-texture-more") {
            return {
              ...action,
              tooltip: targetLabel
                ? `Apply a magnetization texture preset immediately to ${targetLabel} (supports Undo)`
                : "Select a magnetic object in Target to apply a magnetization preset",
            };
          }
          return action;
        }),
      };
    }
    if (group.id === "materials-transform") {
      return {
        ...group,
        actions: group.actions.map((action) => {
          if (action.id === "mat-transform-scope") {
            return {
              ...action,
              active: uiState.transformScope === "texture",
              menu: action.menu?.map((node) =>
                node.type === "radio-group"
                  ? { ...node, value: uiState.transformScope }
                  : node,
              ),
            };
          }
          if (action.id === "mat-transform-tool") {
            return {
              ...action,
              active: uiState.gizmoEnabled,
              menu: action.menu?.map((node) =>
                node.type === "radio-group"
                  ? { ...node, value: uiState.gizmoMode }
                  : node,
              ),
            };
          }
          return action;
        }),
      };
    }
    return group;
  });

  return {
    ...content,
    groups: updatedGroups,
  };
}

function buildPhysicsTabContent(
  content: RibbonTabContent,
  context: RibbonBuildContext,
): RibbonTabContent {
  const discretization = ribbonDiscretization(context);
  const sceneObjects = extractRibbonSceneObjects(
    context.scene,
    context.commandContext,
  );
  const targetLabel = resolvePhysicsTargetLabel({
    sceneObjects,
    selection: context.selection ?? null,
  });
  return {
    ...content,
    groups: content.groups.map((group) =>
      group.id === "physics-core"
        ? {
            ...group,
            subtitle: targetLabel
              ? `${targetLabel} · Global: Demag`
              : "Global: Demag",
            actions: group.actions.map((action) =>
              action.id === "physics-interactions"
                ? {
                    ...action,
                    tooltip: targetLabel
                      ? `Configure local Hamiltonian terms (Exchange, Anisotropy, DMI) on ${targetLabel}`
                      : "Select a magnetic object in Target to configure local Hamiltonian terms (Exchange, Anisotropy, DMI)",
                    menu: physicsInteractionMenu(
                      discretization,
                      context.sessionStatus?.capabilities?.active_lane ?? null,
                    ),
                  }
                : action.id === "physics-global"
                  ? {
                      ...action,
                      tooltip:
                        "Configure global model terms (Demag, External Field, Field Drives) across the whole scene",
                      menu: physicsInteractionMenu(
                        discretization,
                        context.sessionStatus?.capabilities?.active_lane ?? null,
                        "global",
                      ),
                    }
                  : action,
            ),
          }
        : group,
    ),
  };
}

const GLOBAL_OBJECT_TARGET_KINDS: VisualizationTargetKind[] = [
  "object",
  "part",
  "fdm-native-layer",
];

export function resolveRibbonVisualizationTarget({
  discretization,
  fdmMultilayerLayout,
  sceneObjectIds = new Set(),
  selectedMeshPart,
  selection,
  sessionStatus,
  visualizationState,
}: Pick<
  RibbonBuildContext,
  | "fdmMultilayerLayout"
  | "sceneObjectIds"
  | "selectedMeshPart"
  | "selection"
  | "sessionStatus"
  | "visualizationState"
> & {
  discretization?: "fdm" | "fem" | "unknown";
}): VisualizationTargetRef | null {
  if (selection.ref?.type === "mesh-part" && selectedMeshPart) {
    return resolveVisualizationTargetForMeshPart({
      part: selectedMeshPart,
      sceneObjectIds,
      targetRegistry: visualizationState?.targets,
    });
  }

  if (selection.ref?.type === "mesh-part") {
    return {
      id: selection.ref.nodeId,
      kind: "part",
      label: selection.label,
    };
  }

  const resolved = resolveVisualizationTargetFromSelection(selection);
  const effectiveDiscretization =
    discretization ??
    (sessionStatus
      ? resolveSessionDiscretization(sessionStatus) ?? "unknown"
      : "unknown");
  if (
    resolved?.kind === "object" &&
    effectiveDiscretization === "fdm" &&
    fdmMultilayerLayout?.layers?.length
  ) {
    const rawObjectId = resolved.id.startsWith("object:")
      ? resolved.id.slice("object:".length)
      : resolved.id;
    const canonicalObjectId = canonicalVisualizationSceneObjectId(rawObjectId);
    const nativeLayer = fdmMultilayerLayout.layers.find(
      (layer) =>
        layer.object_id === rawObjectId ||
        canonicalVisualizationSceneObjectId(layer.object_id) ===
          canonicalObjectId,
    );
    if (nativeLayer) {
      return targetForFdmNativeLayer(
        nativeLayer.layer_id,
        nativeLayer.magnet_name,
      );
    }
  }

  return resolved;
}

function buildActiveAnalyzePluginCommandsGroup(
  activeModule: RibbonActiveAnalyzeModuleContext | null | undefined,
  context: RibbonBuildContext,
): RibbonTabContent["groups"][number] | null {
  if (!activeModule || activeModule.commands.length === 0) return null;
  return {
    id: `results-module:${activeModule.id}`,
    title: activeModule.label,
    subtitle: "module actions",
    tone: "compose",
    actions: activeModule.commands.map((command) => {
      const enabled =
        context.commandContext && command.isEnabled
          ? command.isEnabled(context.commandContext)
          : true;
      const active =
        context.commandContext && command.isActive
          ? command.isActive(context.commandContext)
          : false;
      const disabledReason =
        !enabled && context.commandContext && command.disabledReason
          ? command.disabledReason(context.commandContext)
          : null;
      return {
        id: command.id,
        commandId: command.id,
        icon: command.icon ?? icon(Sparkles),
        label: command.shortTitle ?? command.title,
        iconColor: C.mauve,
        active,
        disabled: !enabled,
        ...(command.shortcut ? { shortcut: command.shortcut } : {}),
        tooltip: disabledReason ?? command.title,
      };
    }),
  };
}

function buildResultsTabContent(
  content: RibbonTabContent,
  context: RibbonBuildContext,
): RibbonTabContent {
  const pluginGroup =
    context.isAnalyzeViewportActive !== false
      ? buildActiveAnalyzePluginCommandsGroup(context.activeAnalyzeModule, context)
      : null;
  if (!pluginGroup) return content;
  return {
    ...content,
    groups: [...content.groups, pluginGroup],
  };
}

/** All tab content, indexed by tabId for O(1) lookup. */
export const ALL_TAB_CONTENT: Record<string, RibbonTabContent> = {
  home: homeTab,
  view: viewTab,
  definitions: definitionsTab,
  geometry: geometryTab,
  materials: materialsTab,
  physics: physicsTab,
  mesh: meshTab,
  study: studyTab,
  results: resultsTab,
  automation: automationTab,
};

export function buildRibbonTabContent(
  tabId: string,
  context?: RibbonBuildContext,
): RibbonTabContent | undefined {
  const content = ALL_TAB_CONTENT[tabId];
  if (!content) return undefined;
  let resolvedContent = content;

  if (tabId === "home" && context) {
    resolvedContent = {
      ...content,
      groups: content.groups.map((group) =>
        group.id === "workspace"
          ? buildHomeWorkspaceGroup(group, context)
          : group,
      ),
    };
  }

  if (tabId === "view" && context) {
    resolvedContent = {
      ...content,
      groups: content.groups.map((group) =>
        group.id === "view-global-display"
          ? buildViewGlobalDisplayGroup(group, context)
          : group.id === "view-orientation-tools"
            ? buildViewOrientationGroup(group, context)
          : group.id === "view-manipulate"
            ? buildViewManipulateGroup(group, context)
          : group.id === "view-display"
            ? buildViewDisplayGroup(group, context)
          : group.id === "view-selected-display"
            ? buildSelectedVisualizationGroup(context)
            : group,
      ),
    };
  }

  if (tabId === "geometry" && context) {
    resolvedContent = buildGeometryTabContent(content, context);
  }

  if (tabId === "materials") {
    resolvedContent = buildMaterialsTabContent(content, context);
  }

  if (tabId === "physics" && context) {
    resolvedContent = buildPhysicsTabContent(content, context);
  }

  if (tabId === "results" && context) {
    resolvedContent = buildResultsTabContent(content, context);
  }

  if (tabId === "mesh" && context) {
    resolvedContent = buildMeshTabContent(content, context);
  }

  const withCommandState = context?.commands
    ? applyCommandState(resolvedContent, context)
    : resolvedContent;

  return stripRibbonPlaceholders(withCommandState, context?.commands);
}

/**
 * Contextual tab of the analysis module that owns the selected Results node
 * (ADR 0054). Only commands that work today are offered: switching the main
 * view between the analysis chart and the 3D field, and controlling the
 * shown mode field.
 */
export function buildAnalysisContextTabContent(context?: RibbonBuildContext): RibbonTabContent {
  const pluginGroup = context
    ? buildActiveAnalyzePluginCommandsGroup(context.activeAnalyzeModule, context)
    : null;
  const content: RibbonTabContent = {
    tabId: "results",
    groups: [
      {
        id: "analysis-view",
        title: "Layout",
        subtitle: "analyze surface",
        tone: "compute",
        actions: [
          { id: "analysis-show-chart", icon: icon(BarChart3), label: "Charts", iconColor: C.sky, commandId: RIBBON_ANALYSIS_SHOW_CHART_COMMAND },
          { id: "analysis-show-2d", icon: icon(Grid3X3), label: "Analyze 2D", iconColor: C.teal, commandId: RIBBON_RESULTS_LAYOUT_2D_COMMAND },
          { id: "analysis-show-field", icon: icon(Box), label: "Analyze 3D", iconColor: C.mauve, commandId: RIBBON_ANALYSIS_SHOW_FIELD_COMMAND },
          { id: "analysis-show-chart-and-field", icon: icon(Columns2), label: "Split +3D", iconColor: C.lavender, commandId: RIBBON_ANALYSIS_SHOW_CHART_AND_FIELD_COMMAND },
          { id: "analysis-compare-ab", icon: icon(Columns2), label: "Mode A vs B", iconColor: C.mauve, commandId: RIBBON_RESULTS_COMPARE_MODES_AB_COMMAND },
        ],
      },
      {
        id: "analysis-mode-field",
        title: "Mode field",
        subtitle: "harmonic phase",
        tone: "neutral",
        actions: [
          { id: "analysis-stop-animation", icon: icon(Pause), label: "Stop animation", commandId: "analysis.frequency-domain.stop-3d-animation" },
          { id: "analysis-clear-field", icon: icon(Trash2), label: "Clear active mode", commandId: "analysis.frequency-domain.clear-3d-overlay" },
        ],
      },
      ...(pluginGroup ? [pluginGroup] : []),
    ],
  };
  const withCommandState = context?.commands ? applyCommandState(content, context) : content;
  return stripRibbonPlaceholders(withCommandState, context?.commands);
}

/**
 * A tab is offered only while at least one action survives placeholder
 * removal, so a tab whose actions are all `preview` stays out of the strip
 * until it gains a working command.
 */
export function ribbonTabHasContent(tabId: string, commands?: CommandRegistry): boolean {
  const content = ALL_TAB_CONTENT[tabId];
  return Boolean(content) && stripRibbonPlaceholders(content, commands).groups.length > 0;
}

function stripMenuPlaceholders(
  nodes: RibbonMenuNode[],
): RibbonMenuNode[] {
  const result: RibbonMenuNode[] = [];
  for (const node of nodes) {
    if (node.preview) continue;

    if (node.type === "submenu") {
      const children = stripMenuPlaceholders(node.nodes);
      if (hasMenuContent(children)) {
        result.push({ ...node, nodes: children });
      }
      continue;
    }

    if (node.type === "radio-group") {
      const items = node.items.filter((item) => !item.preview);
      if (items.length > 0) result.push({ ...node, items });
      continue;
    }

    if (node.type === "separator") {
      // Collapse separators left adjacent or trailing by removed placeholders.
      if (result.length > 0 && result[result.length - 1].type !== "separator") result.push(node);
      continue;
    }

    result.push(node);
  }
  while (result.length > 0 && result[result.length - 1].type === "separator") result.pop();
  return result;
}

function hasMenuContent(nodes: RibbonMenuNode[]): boolean {
  return nodes.some((node) => {
    if (node.type === "label" || node.type === "separator") return false;
    if (node.type === "submenu") return hasMenuContent(node.nodes);
    if (node.type === "radio-group") return node.items.length > 0;
    return true;
  });
}

/**
 * Removes actions and menu entries explicitly marked `preview` in every build,
 * so development and production render the same set of working commands.
 */
export function stripRibbonPlaceholders(
  content: RibbonTabContent,
  commands?: CommandRegistry,
): RibbonTabContent {
  return {
    ...content,
    groups: content.groups.flatMap((group) => {
      const actions = group.actions.flatMap((action) => {
        if (action.preview) return [];
        const strippedMenu = stripMenuPlaceholders(action.menu ?? []);
        const menu = hasMenuContent(strippedMenu) ? strippedMenu : [];
        const hadMenu = Boolean(action.menu?.length);
        const hasNoMenuAction = hadMenu && menu.length === 0;
        const hasActionCommand = Boolean(
          commands?.get(action.commandId ?? action.id),
        );
        if (hasNoMenuAction && !action.splitButton && !hasActionCommand) return [];

        return [
          hasNoMenuAction && hasActionCommand && !action.splitButton
            ? { ...action, menu: undefined }
            : { ...action, menu: action.menu ? menu : action.menu },
        ];
      });

      return actions.length > 0 ? [{ ...group, actions }] : [];
    }),
  };
}

function buildHomeWorkspaceGroup(
  group: RibbonTabContent["groups"][number],
  context: RibbonBuildContext,
): RibbonTabContent["groups"][number] {
  return {
    ...group,
    actions: group.actions.map((action) =>
      action.id === "home-camera-rotation"
        ? buildCameraRotationModeAction(context)
        : action,
    ),
  };
}

function asRecord(value: unknown): Record<string, unknown> | null {
  return value && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function meshBuildStatus(context: RibbonBuildContext): {
  label: string;
  tone: "success" | "warning" | "danger" | "neutral";
} {
  const current = context.meshBuildCurrent;
  const activeStatus = resolveMeshBuildStatusLabel(
    asRecord(current?.active_build),
    normalizeMeshPipelineStatus(current?.mesh_pipeline_status),
  );
  if (activeStatus !== "idle") {
    return {
      label: activeStatus,
      tone: meshPipelineStatusTone(activeStatus),
    };
  }
  if (current?.last_build_error || context.meshBuildLatest?.last_build_error) {
    return { label: "failed", tone: "danger" };
  }
  if (context.meshBuildLatest?.last_success) {
    return { label: "ready", tone: "success" };
  }
  return { label: "not built", tone: "warning" };
}

function meshLastGoodProvenance(context: RibbonBuildContext): {
  artifact: string;
  sourceSceneRevision: string;
  geometryRealizationRevision: string;
} {
  const lastSuccess = asRecord(context.meshBuildLatest?.last_success);
  const artifact = [
    lastSuccess?.mesh_id,
    lastSuccess?.generation_id,
    lastSuccess?.artifact,
    lastSuccess?.build_id,
  ].find((value) => typeof value === "string" && value.trim().length > 0);
  const sourceSceneRevision =
    context.meshBuildLatest?.source_scene_revision ??
    lastSuccess?.source_scene_revision;
  const geometryRealizationRevision =
    context.meshBuildLatest?.geometry_realization_revision ??
    lastSuccess?.geometry_realization_revision;

  return {
    artifact: typeof artifact === "string" ? artifact : "none",
    sourceSceneRevision:
      sourceSceneRevision === undefined || sourceSceneRevision === null
        ? "unknown"
        : String(sourceSceneRevision),
    geometryRealizationRevision:
      geometryRealizationRevision === undefined ||
      geometryRealizationRevision === null
        ? "unknown"
        : String(geometryRealizationRevision),
  };
}

function buildUnresolvedOrFdmMeshTabContent(
  content: RibbonTabContent,
  discretization: RibbonDiscretization,
  allowCadSelection: boolean,
): RibbonTabContent {
  const overviewLabel = "Open mesh overview";
  const viewGroup = content.groups.find((group) => group.id === "mesh-view");
  if (!viewGroup) return { ...content, groups: [] };

  const cadSizeGroup = allowCadSelection
    ? content.groups.find((group) => group.id === "size")
    : undefined;
  const cadSelectionGroups = cadSizeGroup ? [{
    ...cadSizeGroup,
    actions: cadSizeGroup.actions.filter((action) => action.id === "mesh.edge"),
  }] : [];

  const buildGroup = content.groups.find((group) => group.id === "build");
  const buildGridAction = buildGroup?.actions.find(
    (action) => action.id === "grid.build-fdm",
  );
  const fdmBuildGroups =
    discretization === "fdm" && buildGroup && buildGridAction
      ? [
          {
            ...buildGroup,
            subtitle: "structured grid",
            actions: [buildGridAction],
          },
        ]
      : [];

  return {
    ...content,
    groups: [
      ...fdmBuildGroups,
      ...cadSelectionGroups,
      {
        ...viewGroup,
        title: "Mesh",
        actions: viewGroup.actions
          .map((action) => {
            if (action.id === "mesh-inspector") {
              return {
                ...action,
                id: "mesh.open-overview",
                label: "Mesh overview",
                menu: [
                  {
                    type: "item" as const,
                    id: "mesh.open-overview:grid",
                    label: overviewLabel,
                    commandId: "mesh.open-overview",
                  },
                ] satisfies RibbonMenuNode[],
              };
            }
            // The build pipeline is FEM-only. Do not leave a navigational
            // affordance that can later submit an object_mesh command.
            if (action.id === "mesh-pipeline") return null;
            return action;
          })
          .filter((action): action is NonNullable<typeof action> => action !== null),
      },
    ],
  };
}

function buildMeshTabContent(
  content: RibbonTabContent,
  context: RibbonBuildContext,
): RibbonTabContent {
  const discretization = ribbonDiscretization(context);
  if (discretization !== "fem") {
    // Edge previews the authored CAD before the planner resolves a solver lane.
    return buildUnresolvedOrFdmMeshTabContent(
      content,
      discretization,
      resolveSessionAuthoringDiscretization(context.sessionStatus) === "fem",
    );
  }

  const status = meshBuildStatus(context);
  const lastGood = meshLastGoodProvenance(context);
  const summary = asRecord(context.meshSummary?.mesh_summary);
  const solverMesh = context.meshSemantics?.solver_mesh;
  const nodeCount = summary?.node_count;
  const elementCount = summary?.element_count;
  const objectPolicyCount = context.meshSemantics?.object_configs?.length ?? 0;

  return {
    ...content,
    groups: content.groups.map((group) => {
      if (group.id === "build") {
        const actions = group.actions.filter(
          (action) => action.id !== "grid.build-fdm",
        );
        return {
          ...group,
          subtitle: status.label,
          actions: actions.map((action) => {
            if (action.id === "mesh.build-selected") {
              return {
                ...action,
                active: status.label === "building" || status.label === "running",
                menu: [
                  {
                    type: "label",
                    id: "mesh-build-status:header",
                    label: "Mesh build",
                    badge: status.label,
                  },
                  {
                    type: "status",
                    id: "mesh-build-status:state",
                    label: "State",
                    value: status.label,
                    tone: status.tone,
                  },
                  {
                    type: "status",
                    id: "mesh-build-status:nodes",
                    label: "Nodes",
                    value: String(nodeCount ?? "unknown"),
                  },
                  {
                    type: "status",
                    id: "mesh-build-status:elements",
                    label: "Elements",
                    value: String(elementCount ?? "unknown"),
                  },
                  {
                    type: "status",
                    id: "mesh-build-status:last-good",
                    label: "Last good artifact",
                    value: lastGood.artifact,
                    tone: lastGood.artifact === "none" ? "warning" : "success",
                  },
                  {
                    type: "status",
                    id: "mesh-build-status:source-scene",
                    label: "Source scene revision",
                    value: lastGood.sourceSceneRevision,
                  },
                  {
                    type: "status",
                    id: "mesh-build-status:geometry-realization",
                    label: "Geometry realization",
                    value: lastGood.geometryRealizationRevision,
                  },
                  separator("mesh-build-status:sep"),
                  {
                    type: "item",
                    id: "mesh.build-selected:item",
                    label: "Build shared domain from selection",
                    commandId: "mesh.build-selected",
                    shortcut: "Ctrl+B",
                  },
                  {
                    type: "item",
                    id: "mesh.build-shared-domain:item",
                    label: "Build shared-domain solver mesh",
                    commandId: "mesh.build-shared-domain",
                  },
                  separator("mesh-build-nav:sep"),
                  {
                    type: "item",
                    id: "mesh.open-builds:item",
                    label: "Open build pipeline",
                    commandId: "mesh.open-builds",
                  },
                ] satisfies RibbonMenuNode[],
              };
            }
            if (action.id === "mesh.build-shared-domain") {
              return {
                ...action,
                commandId: "mesh.build-shared-domain",
                menu: [
                  {
                    type: "item",
                    id: "mesh.build-shared-domain:item",
                    label: "Build shared domain mesh",
                    commandId: "mesh.build-shared-domain",
                  },
                  {
                    type: "item",
                    id: "mesh.open-quality:report",
                    label: "Quality report",
                    commandId: "mesh.open-quality",
                  },
                ] satisfies RibbonMenuNode[],
              };
            }
            if (action.id === "mesh-stats") {
              return {
                ...action,
                id: "mesh.open-overview",
                menu: [
                  {
                    type: "status",
                    id: "mesh-stats:mesh",
                    label: "Solver mesh",
                    value: solverMesh?.mesh_name ?? "not built",
                    tone: solverMesh ? "success" : "warning",
                  },
                  {
                    type: "status",
                    id: "mesh-stats:policies",
                    label: "Object policies",
                    value: String(objectPolicyCount),
                  },
                  {
                    type: "item",
                    id: "mesh.open-overview:item",
                    label: "Open mesh overview",
                    commandId: "mesh.open-overview",
                  },
                ] satisfies RibbonMenuNode[],
              };
            }
            return action;
          }),
        };
      }
      if (group.id === "size") {
        return {
          ...group,
          actions: group.actions.map((action) =>
            action.id === "element-size"
              ? {
                  ...action,
                  id: "mesh.open-size-fields",
                  menu: [
                    {
                      type: "label",
                      id: "mesh-size:header",
                      label: "Size semantics",
                      badge: "resource-first",
                    },
                    {
                      type: "item",
                      id: "mesh.open-size-fields:item",
                      label: "Open realized size fields",
                      commandId: "mesh.open-size-fields",
                    },
                    {
                      type: "item",
                      id: "mesh.open-overview:size",
                      label: "Open mesh semantics",
                      commandId: "mesh.open-overview",
                    },
                  ] satisfies RibbonMenuNode[],
                }
              : action,
          ),
        };
      }
      if (group.id === "method") {
        return {
          ...group,
          actions: group.actions.map((action) =>
            action.id === "quality"
              ? {
                  ...action,
                  id: "mesh.open-quality",
                  menu: [
                    {
                      type: "status",
                      id: "mesh-quality:status",
                      label: "Quality",
                      value: status.label,
                      tone: status.tone,
                    },
                    {
                      type: "item",
                      id: "mesh.open-quality:item",
                      label: "Open quality gates",
                      commandId: "mesh.open-quality",
                    },
                  ] satisfies RibbonMenuNode[],
                }
              : action,
          ),
        };
      }
      if (group.id === "mesh-view") {
        return {
          ...group,
          actions: group.actions.map((action) => {
            if (action.id === "mesh-inspector") {
              return {
                ...action,
                id: "mesh.open-overview",
                menu: [
                  {
                    type: "item" as const,
                    id: "mesh.open-shared-domain:item",
                    label: "Shared-domain mesh",
                    commandId: "mesh.open-shared-domain",
                  },
                  {
                    type: "item" as const,
                    id: "mesh.open-regions:item",
                    label: "Regions and mesh parts",
                    commandId: "mesh.open-regions",
                  },
                  {
                    type: "item" as const,
                    id: "mesh.open-quality:item",
                    label: "Quality gates",
                    commandId: "mesh.open-quality",
                  },
                ] satisfies RibbonMenuNode[],
              };
            }
            if (action.id === "mesh-pipeline") {
              return {
                ...action,
                id: "mesh.open-builds",
              };
            }
            return action;
          }),
        };
      }
      return group;
    }),
  };
}

function applyCommandState(
  content: RibbonTabContent,
  context: RibbonBuildContext,
): RibbonTabContent {
  const commandContext = ribbonCommandContext(context);

  return {
    ...content,
    groups: content.groups.map((group) => ({
      ...group,
      actions: group.actions.map((action) => {
        const cmdId = action.commandId ?? action.id;
        const command = context.commands?.get(cmdId);
        const commandRequired = !action.menu?.length || Boolean(action.splitButton);
        const disabledByMissingCommand = commandRequired && !command;
        const disabledByCommand = command
          ? !context.commands?.isEnabled(cmdId, commandContext)
          : false;
        const disabledReason = disabledByMissingCommand
          ? `Command unavailable: ${action.label}`
          : disabledByCommand
            ? command?.disabledReason?.(commandContext) ??
              `Command unavailable: ${action.label}`
            : action.disabled
              ? action.tooltip ?? "This action is unavailable in the current context."
              : null;
        const activeResource = command?.activeResource?.(commandContext) ?? null;
        const feedbackNotice = [...(context.commandFeedback ?? [])]
          .reverse()
          .find((entry) => entry.commandId === cmdId);
        const status = resolveRibbonActionStatus(
          action,
          cmdId,
          context,
          activeResource?.kind === "command",
        );

        return {
          ...action,
          active:
            action.active ??
            (command ? context.commands?.isActive(cmdId, commandContext) : false),
          activeCommandId:
            activeResource?.kind === "command"
              ? activeResource.commandId
              : action.activeCommandId,
          status,
          disabled: action.disabled || disabledByMissingCommand || disabledByCommand,
          menu: action.menu?.map((node) =>
            applyCommandStateToMenuNode(node, context, commandContext),
          ),
          tooltip:
            disabledReason ??
            (status === "pending" || status === "failed"
              ? feedbackNotice?.message
              : undefined) ??
            action.tooltip,
        };
      }),
    })),
  };
}

function resolveRibbonActionStatus(
  action: RibbonTabContent["groups"][number]["actions"][number],
  commandId: string,
  context: RibbonBuildContext,
  commandIsActive: boolean,
): RibbonTabContent["groups"][number]["actions"][number]["status"] {
  if (action.status) return action.status;

  const notice = [...(context.commandFeedback ?? [])]
    .reverse()
    .find((entry) => entry.commandId === commandId);
  if (notice?.status === "pending") {
    if (hasMatchingRunningCommand(notice, context.commandQueue)) return "running";
    return "pending";
  }
  if (notice?.status === "failed") return "failed";

  if (commandIsActive) return "running";
  if (
    (commandId === "mesh.build-selected" || commandId === "mesh.build-shared-domain") &&
    (context.meshBuildCurrent?.last_build_error || context.meshBuildLatest?.last_build_error)
  ) {
    return "failed";
  }
  if (
    (commandId === "mesh.build-selected" || commandId === "mesh.build-shared-domain") &&
    lastSuccessfulMeshIsStale(context)
  ) {
    return "stale";
  }
  return undefined;
}

function hasMatchingRunningCommand(
  notice: CommandFeedbackNotice,
  queue: CommandQueueStatusResource | null | undefined,
): boolean {
  if (!queue) return false;
  const records = notice.backendCommandId
    ? queue.commands.filter((record) => record.command_id === notice.backendCommandId)
    : notice.clientIntentId
      ? queue.commands.filter((record) =>
          record.client_intent_id === notice.clientIntentId &&
          record.kind === notice.clientIntentKind,
        )
      : [];
  if (records.length !== 1) return false;
  const [record] = records;
  if (
    (notice.clientIntentKind && record.kind !== notice.clientIntentKind) ||
    (notice.clientIntentId && record.client_intent_id != null &&
      record.client_intent_id !== notice.clientIntentId)
  ) {
    return false;
  }
  return record.status === "running";
}

function lastSuccessfulMeshIsStale(context: RibbonBuildContext): boolean {
  const builtFrom =
    context.meshManifest?.validated_for_scene_revision ??
    context.meshBuildLatest?.source_scene_revision;
  const currentScene = context.sessionStatus?.resources.scene_revision;
  return (
    builtFrom !== null &&
    builtFrom !== undefined &&
    currentScene !== null &&
    currentScene !== undefined &&
    builtFrom !== currentScene
  );
}

function isCommandDisabled(
  commandId: string | undefined,
  context: RibbonBuildContext,
  commandContext: CommandContext,
): boolean {
  if (!commandId || !context.commands?.get(commandId)) return false;
  return !context.commands.isEnabled(commandId, commandContext);
}

function shouldDisableMissingCommand(
  commandId: string,
  context: RibbonBuildContext,
): boolean {
  return Boolean(context.commands && !context.commands.get(commandId));
}

function ribbonCommandContext(context: RibbonBuildContext): CommandContext {
  const base = context.commandContext ?? { source: "ribbon" as const };
  const resourceData =
    context.visualizationState ||
    context.meshCapabilities !== undefined ||
    context.sessionStatus !== undefined
    ? {
        ...(context.sessionStatus !== undefined
          ? { [SESSION_STATUS_RESOURCE_KEY]: context.sessionStatus }
          : {}),
        ...(context.visualizationState
          ? { [VISUALIZATION_STATE_PATH]: context.visualizationState }
          : {}),
        ...(context.meshCapabilities !== undefined
          ? { [MESHING_CAPABILITIES_PATH]: context.meshCapabilities }
          : {}),
        ...base.resourceData,
      }
    : base.resourceData;
  const selectionController = base.selection as
    | { get?: () => Selection; set?: (...args: unknown[]) => void }
    | undefined;
  const selection = {
    get:
      typeof selectionController?.get === "function"
        ? () => selectionController.get?.() ?? context.selection
        : () => context.selection,
    set:
      typeof selectionController?.set === "function"
        ? (...args: unknown[]) => selectionController.set?.(...args)
        : () => undefined,
  } as unknown as CommandContext["selection"];

  return {
    ...base,
    api: (base.api ?? context.api) as CommandContext["api"],
    resourceData,
    resources: (base.resources ?? context.resources) as CommandContext["resources"],
    selection,
    visualization: base.visualization ?? context.visualization,
    visualizationTarget:
      base.visualizationTarget ?? resolveRibbonVisualizationTarget(context),
  };
}

function applyCommandStateToMenuNode(
  node: RibbonMenuNode,
  context: RibbonBuildContext,
  commandContext: CommandContext,
): RibbonMenuNode {
  if (node.type === "checkbox") {
    const cmdId = node.commandId ?? node.id;
    const command = context.commands?.get(cmdId);
    const disabledByMissingCommand = shouldDisableMissingCommand(cmdId, context);
    const disabledByCommand = isCommandDisabled(cmdId, context, commandContext);
    const disabledReason = disabledByMissingCommand
      ? `Command unavailable: ${node.label}`
      : disabledByCommand
        ? command?.disabledReason?.({ ...commandContext, input: node.checked }) ??
          `Command unavailable: ${node.label}`
        : node.disabled
          ? node.tooltip ?? "This option is unavailable in the current context."
          : null;

    if (command) {
      return {
        ...node,
        checked: command.isActive
          ? context.commands?.isActive(cmdId, commandContext) ?? node.checked
          : node.checked,
        disabled: node.disabled || disabledByMissingCommand || disabledByCommand,
        tooltip: disabledReason ?? node.tooltip,
      };
    }

    return {
      ...node,
      disabled: node.disabled || disabledByMissingCommand || disabledByCommand,
      tooltip: disabledReason ?? node.tooltip,
    };
  }

  if (node.type === "item") {
    const cmdId = node.commandId ?? node.id;
    const nodeCommandContext = {
      ...commandContext,
      input: node.commandInput,
    };
    const disabledByMissingCommand = shouldDisableMissingCommand(cmdId, context);
    const disabledByCommand = isCommandDisabled(
      cmdId,
      context,
      nodeCommandContext,
    );
    const disabledReason = disabledByMissingCommand
      ? `Command unavailable: ${node.label}`
      : disabledByCommand
        ? context.commands?.get(cmdId)?.disabledReason?.(nodeCommandContext) ??
          `Command unavailable: ${node.label}`
        : node.disabled
          ? node.tooltip ?? "This option is unavailable in the current context."
          : null;

    return {
      ...node,
      disabled: node.disabled || disabledByMissingCommand || disabledByCommand,
      // Match action precedence: while disabled, the reason replaces the static tooltip.
      tooltip: disabledReason ?? node.tooltip,
    };
  }

  if (node.type === "radio-group") {
    return {
      ...node,
      items: node.items.map((item) => {
        const cmdId = item.commandId ?? node.commandId ?? node.id;
        const itemContext = {
          ...commandContext,
          input: item.commandInput ?? item.value,
        };
        const missing = shouldDisableMissingCommand(cmdId, context);
        const disabledByCommand = isCommandDisabled(cmdId, context, itemContext);
        const reason = missing
          ? `Command unavailable: ${item.label}`
          : disabledByCommand
            ? context.commands?.get(cmdId)?.disabledReason?.(itemContext) ??
              `Command unavailable: ${item.label}`
            : item.disabled || node.disabled
              ? item.tooltip ?? node.tooltip ?? "This option is unavailable in the current context."
              : null;
        return {
          ...item,
          disabled: item.disabled || missing || disabledByCommand,
          tooltip: reason ?? item.tooltip,
        };
      }),
    };
  }

  if (node.type === "submenu") {
    return {
      ...node,
      tooltip: node.disabled
        ? node.tooltip ?? "This option is unavailable in the current context."
        : node.tooltip,
      nodes: node.nodes.map((child) =>
        applyCommandStateToMenuNode(child, context, commandContext),
      ),
    };
  }

  if (node.type === "slider") {
    const cmdId = node.commandId ?? node.id;
    const missing = shouldDisableMissingCommand(cmdId, context);
    const disabledByCommand = isCommandDisabled(
      cmdId,
      context,
      { ...commandContext, input: node.value },
    );
    const reason = missing
      ? `Command unavailable: ${node.label}`
      : disabledByCommand
        ? context.commands?.get(cmdId)?.disabledReason?.({ ...commandContext, input: node.value }) ??
          `Command unavailable: ${node.label}`
        : node.disabled
          ? node.tooltip ?? "This option is unavailable in the current context."
          : null;
    return {
      ...node,
      disabled: node.disabled || missing || disabledByCommand,
      tooltip: reason ?? node.tooltip,
    };
  }

  if (node.type === "color") {
    const cmdId = node.commandId ?? node.id;
    const missing = shouldDisableMissingCommand(cmdId, context);
    const nodeContext = { ...commandContext, input: node.value };
    const disabledByCommand = isCommandDisabled(
      cmdId,
      context,
      nodeContext,
    );
    const reason = missing
      ? `Command unavailable: ${node.label}`
      : disabledByCommand
        ? context.commands?.get(cmdId)?.disabledReason?.(nodeContext) ??
          `Command unavailable: ${node.label}`
        : node.disabled
          ? node.tooltip ?? "This option is unavailable in the current context."
          : null;
    return {
      ...node,
      disabled: node.disabled || missing || disabledByCommand,
      tooltip: reason ?? node.tooltip,
    };
  }

  if (node.type === "text") {
    const cmdId = node.commandId ?? node.id;
    const missing = shouldDisableMissingCommand(cmdId, context);
    const nodeContext = { ...commandContext, input: node.value };
    const disabledByCommand = isCommandDisabled(
      cmdId,
      context,
      nodeContext,
    );
    const reason = missing
      ? `Command unavailable: ${node.label}`
      : disabledByCommand
        ? context.commands?.get(cmdId)?.disabledReason?.(nodeContext) ??
          `Command unavailable: ${node.label}`
        : node.disabled
          ? node.tooltip ?? "This option is unavailable in the current context."
          : null;
    return {
      ...node,
      disabled: node.disabled || missing || disabledByCommand,
      tooltip: reason ?? node.tooltip,
    };
  }

  return node;
}

function buildViewGlobalDisplayGroup(
  group: RibbonTabContent["groups"][number],
  context: RibbonBuildContext,
): RibbonTabContent["groups"][number] {
  const sceneObjects = extractRibbonSceneObjects(
    context.scene,
    context.commandContext,
  );
  const activeTarget = resolveRibbonVisualizationTarget(context);
  const targetSummary = activeViewTargetSummary(activeTarget, sceneObjects);
  const discretization = ribbonDiscretization(context);
  const utilityActions = buildViewTargetUtilityActions({
    discretization,
    fdmMultilayerLayout: context.fdmMultilayerLayout,
    sceneObjects,
    target: activeTarget,
  });

  return {
    ...group,
    title: "Display",
    subtitle: targetSummary.label,
    actions: group.actions.flatMap((action) => {
      if (action.id === "view-airbox") {
        // Airbox visualization is a public target on both FEM and FDM lanes;
        // fail closed only while the discretization lane is unresolved.
        return discretization !== "unknown"
          ? [buildAirboxAction(context), ...utilityActions]
          : utilityActions;
      }
      if (action.id === "view-surface") return [buildSurfaceAction(context)];
      if (action.id === "view-texture") return [buildTextureAction(context)];
      if (action.id === "view-quantity") return [buildQuantityAction(context)];
      if (action.id === "view-vectors") return [buildVectorsAction(context)];
      if (action.id === "view-render-quality") {
        return [buildRenderQualityAction(context)];
      }
      if (action.id === "view-render-layers") return [buildMeshViewAction(context)];
      return [action];
    }),
  };
}

function buildRenderQualityAction({
  commandContext = { source: "ribbon" },
  commands,
}: RibbonBuildContext): RibbonTabContent["groups"][number]["actions"][number] {
  const profile =
    activeCommandValue(commands, commandContext, [
      ["viewport-3d.profile-interactive-lite", "interactive-lite"],
      ["viewport-3d.profile-interactive", "interactive"],
      ["viewport-3d.profile-balanced", "balanced"],
      ["viewport-3d.profile-figure", "figure"],
      ["viewport-3d.profile-capture", "capture"],
    ]) ?? "interactive";

  return {
    id: "view-render-quality",
    icon: icon(Monitor),
    label: "Quality",
    active: profile !== "interactive",
    iconColor: "text-green-300",
    menu: [
      {
        type: "radio-group",
        id: "3d-quality:profile",
        label: "3D quality profile",
        value: profile,
        items: [
          {
            commandId: "viewport-3d.profile-interactive-lite",
            label: VIEWPORT_3D_QUALITY_PROFILE_LABELS["interactive-lite"],
            value: "interactive-lite",
          },
          {
            commandId: "viewport-3d.profile-interactive",
            label: VIEWPORT_3D_QUALITY_PROFILE_LABELS.interactive,
            value: "interactive",
          },
          {
            commandId: "viewport-3d.profile-balanced",
            label: VIEWPORT_3D_QUALITY_PROFILE_LABELS.balanced,
            value: "balanced",
          },
          {
            commandId: "viewport-3d.profile-figure",
            label: VIEWPORT_3D_QUALITY_PROFILE_LABELS.figure,
            value: "figure",
          },
          {
            commandId: "viewport-3d.profile-capture",
            label: "Capture",
            value: "capture",
          },
        ],
      },
      { type: "separator", id: "3d-quality:s0" },
      {
        type: "item",
        id: "3d-quality:capture-frame",
        label: "Capture current frame",
        commandId: "viewport-3d.capture-frame",
      },
    ],
  };
}

function buildViewOrientationGroup(
  group: RibbonTabContent["groups"][number],
  context: RibbonBuildContext,
): RibbonTabContent["groups"][number] {
  return {
    ...group,
    actions: group.actions.map((action) =>
      action.id === "view-hsl-reference"
        ? buildHslReferenceAction(context)
        : action,
    ),
  };
}

function buildViewManipulateGroup(
  group: RibbonTabContent["groups"][number],
  { commandContext = { source: "ribbon" }, commands }: RibbonBuildContext,
): RibbonTabContent["groups"][number] {
  return {
    ...group,
    actions: group.actions.map((action) =>
      action.id === "viewport-3d.inspect-toggle"
        ? {
            ...action,
            active: Boolean(
              commands?.isActive("viewport-3d.inspect-toggle", commandContext),
            ),
          }
        : action,
    ),
  };
}

function buildViewDisplayGroup(
  group: RibbonTabContent["groups"][number],
  context: RibbonBuildContext,
): RibbonTabContent["groups"][number] {
  return {
    ...group,
    actions: group.actions.map((action) =>
      action.id === "view-camera"
        ? buildViewCameraAction(context)
      : action.id === "view-dimension-frame"
        ? buildDimensionFrameAction(context)
      : action.id === "view-topography"
        ? buildTopographyAction(context)
        : action,
    ),
  };
}

function buildHslReferenceAction({
  commandContext = { source: "ribbon" },
  commands,
}: RibbonBuildContext): RibbonTabContent["groups"][number]["actions"][number] {
  const hslReferenceValue =
    activeCommandValue(commands, commandContext, [
      ["viewport-3d.hsl-reference-auto", "auto"],
      ["viewport-3d.hsl-reference-on", "on"],
      ["viewport-3d.hsl-reference-off", "off"],
    ]) ?? "auto";

  return {
    id: "view-hsl-reference",
    icon: icon(Target),
    label: "HSL Sphere",
    active: hslReferenceValue !== "off",
    iconColor: "text-fuchsia-300",
    menu: [
      {
        type: "radio-group",
        id: "orientation:hsl-reference",
        label: "Visibility",
        value: hslReferenceValue,
        items: [
          {
            commandId: "viewport-3d.hsl-reference-auto",
            label: "Auto",
            value: "auto",
          },
          {
            commandId: "viewport-3d.hsl-reference-on",
            label: "On",
            value: "on",
          },
          {
            commandId: "viewport-3d.hsl-reference-off",
            label: "Off",
            value: "off",
          },
        ],
      },
    ],
  };
}

function buildCameraRotationModeAction({
  commandContext = { source: "ribbon" },
  commands,
}: RibbonBuildContext): RibbonTabContent["groups"][number]["actions"][number] {
  const rotationMode =
    activeCommandValue(commands, commandContext, [
      ["viewport-3d.rotation-camera", "camera"],
      ["viewport-3d.rotation-object", "object"],
    ]) ?? "object";

  return {
    id: "home-camera-rotation",
    icon: icon(Camera),
    label: "Rotation mode",
    active: rotationMode === "camera",
    iconColor: "text-sky-300",
    menu: [
      {
        type: "radio-group",
        id: "home-camera:rotation-mode",
        label: "Rotation mode",
        value: rotationMode,
        items: [
          {
            commandId: "viewport-3d.rotation-camera",
            label: "Free camera",
            value: "camera",
          },
          {
            commandId: "viewport-3d.rotation-object",
            label: "Object orbit",
            value: "object",
          },
        ],
      },
    ],
  };
}

function buildViewCameraAction({
  commandContext = { source: "ribbon" },
  commands,
}: RibbonBuildContext): RibbonTabContent["groups"][number]["actions"][number] {
  const rotationMode =
    activeCommandValue(commands, commandContext, [
      ["viewport-3d.rotation-camera", "camera"],
      ["viewport-3d.rotation-object", "object"],
    ]) ?? "object";

  return {
    id: "view-camera",
    icon: icon(Camera),
    label: "Camera settings",
    active: rotationMode === "camera",
    iconColor: "text-sky-300",
    menu: [
      {
        type: "item",
        id: "camera:parameters",
        label: "Camera parameters",
        commandId: "viewport-3d.open-camera-dialog",
      },
      {
        type: "radio-group",
        id: "view-camera:rotation-mode",
        label: "Rotation mode",
        value: rotationMode,
        items: [
          {
            commandId: "viewport-3d.rotation-camera",
            label: "Camera center",
            value: "camera",
          },
          {
            commandId: "viewport-3d.rotation-object",
            label: "Object target",
            value: "object",
          },
        ],
      },
      {
        type: "submenu",
        id: "camera:view-direction",
        label: "View direction",
        nodes: VIEW_DIRECTION_COMMANDS.map((command) => ({
          type: "item" as const,
          id: `camera:${command.id}`,
          label: command.label,
          commandId: command.id,
        })),
      },
      { type: "separator", id: "camera:rotation-separator" },
      { type: "item", id: "camera:focus", label: "Focus selected", preview: true, disabled: true },
      { type: "item", id: "camera:frame-all", label: "Frame all", preview: true, disabled: true },
    ],
  };
}

function buildTopographyAction({
  commandContext = { source: "ribbon" },
  commands,
}: RibbonBuildContext): RibbonTabContent["groups"][number]["actions"][number] {
  const commandId = "viewport-3d.fdm-topography-toggle";
  const available = Boolean(
    commands?.isEnabled(commandId, commandContext),
  );
  const disabledReason = available
    ? null
    : commands?.get(commandId)?.disabledReason?.(commandContext) ??
      "Voxel topography is unavailable for this session.";
  const enabled = available && Boolean(
    commands?.isActive("viewport-3d.fdm-topography-toggle", commandContext),
  );
  const component =
    activeCommandValue(commands, commandContext, [
      ["viewport-3d.fdm-topography-component-z", "z"],
      ["viewport-3d.fdm-topography-component-magnitude", "magnitude"],
      ["viewport-3d.fdm-topography-component-x", "x"],
      ["viewport-3d.fdm-topography-component-y", "y"],
    ]) ?? "z";

  return {
    id: "view-topography",
    icon: icon(Sparkles),
    label: "Topography",
    active: enabled,
    disabled: !available,
    iconColor: "text-amber-300",
    tooltip: disabledReason ?? undefined,
    menu: [
      { type: "label", id: "topography:header", label: "Topography", badge: "FDM" },
      {
        type: "checkbox",
        id: "topography:enabled",
        label: "Voxel topography",
        checked: enabled,
        commandId: "viewport-3d.fdm-topography-toggle",
      },
      {
        type: "slider",
        id: "topography:amplitude",
        label: "Amplitude",
        value: 0,
        min: -16,
        max: 16,
        step: 0.25,
        unit: "cells",
        commandId: "viewport-3d.fdm-topography-amplitude",
        commandInput: (value: number) => value,
      },
      {
        type: "radio-group",
        id: "topography:component",
        label: "Component",
        value: component,
        items: [
          {
            commandId: "viewport-3d.fdm-topography-component-z",
            label: "Z",
            value: "z",
          },
          {
            commandId: "viewport-3d.fdm-topography-component-magnitude",
            label: "Magnitude",
            value: "magnitude",
          },
          {
            commandId: "viewport-3d.fdm-topography-component-x",
            label: "X",
            value: "x",
          },
          {
            commandId: "viewport-3d.fdm-topography-component-y",
            label: "Y",
            value: "y",
          },
        ],
      },
    ],
  };
}

function activeCommandValue(
  commands: CommandRegistry | undefined,
  commandContext: CommandContext,
  candidates: Array<[commandId: string, value: string]>,
): string | null {
  return candidates.find(([commandId]) =>
    commands?.isActive(commandId, commandContext),
  )?.[1] ?? null;
}

function surfaceColorSourceLabel(source: SurfaceColorSource): string {
  return (
    SURFACE_COLOR_SOURCE_ITEMS.find((item) => item.value === source)?.label ??
    source
  );
}

function isStaticReadOnlyMaterialField(
  quantity: FieldCatalogResource["quantities"][number],
): boolean {
  const id = quantity.quantity_id.trim().toLowerCase();
  if (id.startsWith("mat_")) return true;
  const record = quantity as {
    delivery?: { reason_code?: string | null } | null;
    reason_code?: string | null;
  };
  const reasonCode = (
    record.reason_code ??
    record.delivery?.reason_code ??
    ""
  ).toLowerCase();
  return reasonCode === "prepared_damping_read_only";
}

export function surfaceFieldStatus(
  source: SurfaceColorSource,
  status: RibbonSessionStatus | null | undefined,
  fieldCatalog?: FieldCatalogResource | null,
): {
  tone: "success" | "warning" | "danger" | "neutral";
  value: string;
} {
  if (source === "solid") {
    return { tone: "neutral", value: "not required" };
  }
  const revision = Math.max(
    typeof status?.resources.field_revision === "number"
      ? status.resources.field_revision
      : 0,
    typeof status?.resources.fields_revision === "number"
      ? status.resources.fields_revision
      : 0,
  );
  if (fieldCatalog) {
    const hasSpatialField = fieldCatalog.quantities.some(
      (q) =>
        Boolean(q.available) &&
        !isStaticReadOnlyMaterialField(q) &&
        (q.quantity_id === "m" ||
          q.quantity_id === "magnetization" ||
          fieldCatalogQuantitySupportsSpatialVisualization(q)),
    );
    if (!hasSpatialField) {
      return { tone: "warning", value: "none" };
    }
    return {
      tone: "success",
      value: revision > 0 ? `available r${revision}` : "available",
    };
  }
  if (revision > 0) {
    return { tone: "success", value: `available r${revision}` };
  }
  return status
    ? { tone: "warning", value: "none" }
    : { tone: "neutral", value: "loading" };
}

function resolveActiveRibbonTargetAndSettings(context: RibbonBuildContext) {
  const sceneObjects = extractRibbonSceneObjects(
    context.scene,
    context.commandContext,
  );
  const rawTarget = resolveRibbonVisualizationTarget(context);
  const isAirbox = isAirboxLikeVisualizationTarget(rawTarget);
  const target = isAirbox ? AIRBOX_VISUALIZATION_TARGET : rawTarget;
  const summary = activeViewTargetSummary(
    target,
    sceneObjects,
    context.fdmMultilayerLayout,
  );
  if (!target) {
    const baseSettings = context.visualizationState
      ? resolveGlobalObjectVisualizationSettings(context.visualizationState)
      : undefined;
    const settings = context.visualization.getDefaultSettings("object", baseSettings);
    return {
      effectiveSettings: resolveEffectiveVisualizationSettings(settings),
      isAirbox: false,
      settings,
      summary,
      target: null,
    };
  }
  const resolved = resolveTargetVisualization({
    snapshot: context.visualizationSnapshot,
    target,
    visualizationState: context.visualizationState,
  });
  return {
    effectiveSettings: resolved.effectiveSettings,
    isAirbox,
    settings: resolved.settings,
    summary,
    target,
  };
}

function withVisibleIfEnabling(
  currentlyVisible: boolean,
  enabling: boolean,
  patch: VisualizationTargetPatch,
): VisualizationTargetPatch {
  return enabling && !currentlyVisible ? { visible: true, ...patch } : patch;
}

function buildSurfaceAction(
  context: RibbonBuildContext,
): RibbonTabContent["groups"][number]["actions"][number] {
  const { effectiveSettings, isAirbox, settings, summary, target } =
    resolveActiveRibbonTargetAndSettings(context);
  const passControlsDisabled = !target && !settings.visible;
  const airboxRenderMode = settings.pointsVisible
    ? "points"
    : settings.wireframeVisible
      ? "wireframe"
      : "off";
  const patchCommandId = target
    ? RIBBON_VISUALIZATION_PATCH_TARGET_COMMAND
    : RIBBON_VISUALIZATION_PATCH_DEFAULTS_COMMAND;
  const patchInput = (
    patch: VisualizationTargetPatch,
    enablingPass = false,
  ) =>
    target
      ? visualizationTargetCommandInput(
          target,
          withVisibleIfEnabling(settings.visible, enablingPass, patch),
        )
      : visualizationDefaultsCommandInput(patch, GLOBAL_OBJECT_TARGET_KINDS, {
          clearConflictingOverrides: true,
        });

  return {
    id: "view-surface",
    icon: icon(Box),
    label: "Surface",
    iconColor: "text-teal-300",
    tooltip: target
      ? `Display passes (Surface, Wireframe, Bounds, Points) for ${summary.label}`
      : "Display passes (Surface, Wireframe, Bounds, Points) for All Objects",
    menu: [
      {
        type: "label",
        id: "surface:header",
        label: target ? `Display · ${summary.label}` : "Surface display",
        badge: isAirbox
          ? effectiveSettings.wireframeVisible || effectiveSettings.pointsVisible
            ? "on"
            : "off"
          : effectiveSettings.shaderVisible
            ? "on"
            : "off",
      },
      {
        type: "status",
        id: "surface:scope",
        label: "Scope",
        value: target
          ? isAirbox
            ? "Airbox (Universe)"
            : `${summary.detail}: ${summary.label}`
          : "All Objects (Default)",
      },
      ...(target
        ? [
            {
              type: "checkbox" as const,
              id: "surface:target-visible",
              label: isAirbox ? "Airbox visible" : `${summary.label} visible`,
              checked: settings.visible,
              commandId: RIBBON_VISUALIZATION_PATCH_TARGET_COMMAND,
              commandInput: (checked: boolean) =>
                visualizationTargetCommandInput(target, { visible: checked }),
            },
          ]
        : []),
      {
        type: "checkbox",
        id: "surface:visible",
        label: "Surface on/off",
        checked: isAirbox ? false : effectiveSettings.shaderVisible,
        disabled: isAirbox || passControlsDisabled,
        tooltip: isAirbox
          ? "Airbox renders wireframe, bounds, points, and vectors (no shaded surface)."
          : undefined,
        commandId: patchCommandId,
        commandInput: (checked: boolean) =>
          patchInput({ shaderVisible: checked }, checked),
      },
      { type: "separator", id: "surface:s0" },
      {
        type: "radio-group",
        id: "surface:mesh-display",
        label: "Render mode",
        value: isAirbox ? airboxRenderMode : settings.renderMode,
        items: isAirbox
          ? [
              { value: "wireframe", label: "Wireframe" },
              { value: "points", label: "Points" },
              { value: "off", label: "Off" },
            ]
          : MESH_RENDER_ITEMS,
        disabled: passControlsDisabled,
        commandId: patchCommandId,
        commandInput: (value: string) =>
          patchInput(
            value === "off"
              ? {
                  pointsVisible: false,
                  shaderVisible: false,
                  wireframeVisible: false,
                }
              : renderModePatch(value as VisualizationRenderMode),
            value !== "off",
          ),
      },
      {
        type: "checkbox",
        id: "surface:wireframe",
        label: "Wireframe on/off",
        checked: effectiveSettings.wireframeVisible,
        disabled: passControlsDisabled,
        commandId: patchCommandId,
        commandInput: (checked: boolean) =>
          patchInput({ wireframeVisible: checked }, checked),
      },
      {
        type: "checkbox",
        id: "surface:frame",
        label: "Bounds / Frame on/off",
        checked: effectiveSettings.boundsVisible,
        disabled: passControlsDisabled,
        commandId: patchCommandId,
        commandInput: (checked: boolean) =>
          patchInput({ boundsVisible: checked }, checked),
      },
      {
        type: "checkbox",
        id: "surface:points",
        label: "Points on/off",
        checked: effectiveSettings.pointsVisible,
        disabled: passControlsDisabled,
        commandId: patchCommandId,
        commandInput: (checked: boolean) =>
          patchInput({ pointsVisible: checked }, checked),
      },
      {
        type: "slider",
        id: "surface:opacity",
        label: isAirbox ? "Airbox opacity" : "Surface opacity",
        value: settings.surfaceOpacityPercent,
        min: 0,
        max: 100,
        step: 1,
        unit: "%",
        disabled: passControlsDisabled,
        commandId: patchCommandId,
        commandInput: (value: number) =>
          patchInput({ surfaceOpacityPercent: value }),
      },
    ],
  };
}

function buildTextureAction(
  context: RibbonBuildContext,
): RibbonTabContent["groups"][number]["actions"][number] {
  const { isAirbox, settings, summary, target } =
    resolveActiveRibbonTargetAndSettings(context);
  const fieldStatus = surfaceFieldStatus(
    settings.surfaceColorSource,
    context.sessionStatus,
    context.fieldCatalog,
  );
  const patchCommandId = target
    ? RIBBON_VISUALIZATION_PATCH_TARGET_COMMAND
    : RIBBON_VISUALIZATION_PATCH_DEFAULTS_COMMAND;
  const patch = (patchValue: VisualizationTargetPatch) =>
    target
      ? visualizationTargetCommandInput(target, patchValue)
      : visualizationDefaultsCommandInput(patchValue, GLOBAL_OBJECT_TARGET_KINDS, {
          clearConflictingOverrides: true,
        });

  return {
    id: "view-texture",
    icon: icon(Sparkles),
    label: "Texture",
    active: !isAirbox && settings.surfaceColorSource !== "solid",
    disabled: isAirbox,
    tooltip: isAirbox
      ? "Airbox has no shaded surface — use Vectors coloring instead."
      : target
        ? `Surface coloring for ${summary.label}`
        : "Surface coloring for All Objects",
    iconColor: "text-purple-300",
    menu: [
      {
        type: "label",
        id: "texture:header",
        label: target ? `Surface coloring · ${summary.label}` : "Surface coloring",
        badge: surfaceColorSourceLabel(settings.surfaceColorSource),
      },
      {
        type: "radio-group",
        id: "texture:source",
        label: "Color source",
        value: settings.surfaceColorSource,
        items: SURFACE_COLOR_SOURCE_ITEMS,
        disabled: isAirbox,
        commandId: patchCommandId,
        commandInput: (value: string) =>
          patch({ surfaceColorSource: value as SurfaceColorSource }),
      },
      { type: "separator", id: "texture:s0" },
      {
        type: "status",
        id: "texture:field-status",
        label: "Field status",
        tone: fieldStatus.tone,
        value: fieldStatus.value,
      },
    ],
  };
}

function buildQuantityAction(
  context: RibbonBuildContext,
): RibbonTabContent["groups"][number]["actions"][number] {
  const state = context.visualizationState;
  const { isAirbox, settings, summary, target } =
    resolveActiveRibbonTargetAndSettings(context);
  const activeQuantityId = normalizeQuantityIdOrDefault(
    target
      ? settings.activeQuantityId
      : state?.quantity?.active_quantity_id ?? state?.active_quantity_id,
  );
  const targetQuantityOverrideCount = target
    ? 0
    : state?.overrides?.filter((entry) => {
        const quantityId = entry.quantity?.active_quantity_id;
        return Boolean(quantityId && !sameQuantityId(quantityId, activeQuantityId));
      }).length ?? 0;
  const hasMixedTargetQuantities = targetQuantityOverrideCount > 0;
  const overlayVisible = state?.layers?.quantity_overlay?.visible ?? true;
  const autoContrast = state?.quantity?.auto_contrast ?? state?.auto_contrast ?? true;
  const colormap = state?.quantity?.colormap ?? state?.colormap ?? "viridis";
  const vectorColorMode =
    state?.vector_style?.color_mode ?? "orientation";
  const quantityItems = quantityItemsForVisualizationTarget(
    activeQuantityId,
    target ? (isAirbox ? "airbox" : target.kind) : undefined,
    context.fieldCatalog,
    context.quantityCatalog,
  );
  const activeQuantityLabel =
    quantityItems.find((item) => item.value === activeQuantityId)?.label ??
    activeQuantityId;
  return {
    id: "view-quantity",
    icon: icon(hasMixedTargetQuantities ? AlertTriangle : Sigma),
    label: "Quantity",
    iconColor: hasMixedTargetQuantities ? "text-amber-300" : "text-sky-300",
    disabled: !target && !context.api,
    tooltip: target
      ? `Active displayed quantity for ${summary.label}: ${activeQuantityLabel}`
      : `Active global quantity: ${activeQuantityLabel}`,
    menu: [
      {
        type: "label",
        id: "quantity:header",
        label: target ? `Quantity · ${summary.label}` : "Active quantity",
      },
      {
        type: "status",
        id: "quantity:current",
        label: "Current",
        value: activeQuantityLabel,
      },
      ...(hasMixedTargetQuantities
        ? [
            {
              type: "status" as const,
              id: "quantity:mixed-targets",
              label: "Target quantities",
              tone: "warning" as const,
              value: `${targetQuantityOverrideCount} target override${
                targetQuantityOverrideCount === 1 ? "" : "s"
              }`,
            },
          ]
        : []),
      {
        type: "checkbox",
        id: "quantity:overlay-visible",
        label: "Quantity overlay on/off",
        checked: overlayVisible,
        disabled: !context.api,
        commandId: RIBBON_VISUALIZATION_PATCH_STATE_COMMAND,
        commandInput: (checked: boolean) =>
          visualizationStateCommandInput({
            layers: { quantity_overlay: { visible: checked } },
          }),
      },
      { type: "separator", id: "quantity:s0" },
      {
        type: "radio-group",
        id: "quantity:source",
        label: "Quantity source",
        value: activeQuantityId,
        items: quantityItems,
        disabled: !target && !context.api,
        commandId: target
          ? RIBBON_VISUALIZATION_PATCH_TARGET_COMMAND
          : RIBBON_VISUALIZATION_APPLY_GLOBAL_QUANTITY_COMMAND,
        commandInput: (value: string) =>
          target
            ? visualizationTargetCommandInput(target, {
                activeQuantityId: normalizeQuantityIdOrDefault(value),
              })
            : globalQuantityCommandInput(
                value,
                hasMixedTargetQuantities,
                hasMixedTargetQuantities,
                targetQuantityOverrideCount,
              ),
      },
      { type: "separator", id: "quantity:s1" },
      {
        type: "submenu",
        id: "quantity:colormap",
        label: "Colormap",
        disabled: !context.api,
        nodes: [
          {
            type: "radio-group",
            id: "quantity:shader",
            label: "Colormap",
            value: colormap,
            items: SCALAR_COLOR_PALETTE_ITEMS,
            commandId: RIBBON_VISUALIZATION_PATCH_STATE_COMMAND,
            commandInput: (value: string) =>
              visualizationStateCommandInput({
                colormap: value,
                quantity: { colormap: value },
              }),
          },
          {
            type: "checkbox",
            id: "quantity:auto-scale",
            label: "Auto-scale range",
            checked: autoContrast,
            commandId: RIBBON_VISUALIZATION_PATCH_STATE_COMMAND,
            commandInput: (checked: boolean) =>
              visualizationStateCommandInput({
                auto_contrast: checked,
                quantity: { auto_contrast: checked },
              }),
          },
          { type: "separator", id: "quantity:colormap:s0" },
          {
            type: "radio-group",
            id: "quantity:vector-coloring",
            label: "Vector coloring",
            value: vectorColorMode,
            items: VECTOR_COLOR_ITEMS,
            commandId: RIBBON_VISUALIZATION_PATCH_STATE_COMMAND,
            commandInput: (value: string) =>
              visualizationStateCommandInput({
                vector_style: { color_mode: value as VectorColorModePatch },
              }),
          },
          {
            type: "color",
            id: "quantity:vector-mono-color",
            label: "Monochrome vector color",
            value: state?.vector_style?.mono_color ?? "var(--fm-accent)",
            disabled: true,
          },
        ],
      },
    ],
  };
}

function buildVectorsAction(
  context: RibbonBuildContext,
): RibbonTabContent["groups"][number]["actions"][number] {
  const state = context.visualizationState;
  const vectorLayer = state?.layers?.vectors;
  const vectorStyle = state?.vector_style;
  const { effectiveSettings, isAirbox, settings, summary, target } =
    resolveActiveRibbonTargetAndSettings(context);
  const objectVectorSettings = context.visualization.getDefaultSettings("object");
  const objectVectorScope = target
    ? settings.geometryScope
    : context.visualizationSnapshot.defaults.object?.geometryScope ?? "full";
  const visible = target
    ? effectiveSettings.vectorsVisible
    : vectorLayer?.visible ?? state?.vector_glyphs ?? objectVectorSettings.vectorsVisible;
  const density = target
    ? settings.vectorBudget
    : vectorLayer?.density ??
      state?.vector_density ??
      state?.sampling?.max_glyphs ??
      objectVectorSettings.vectorBudget ??
      1200;
  const targetNativeLayer =
    target?.kind === "fdm-native-layer"
      ? context.fdmMultilayerLayout?.layers?.find(
          (layer) =>
            target.id ===
            `fdm-native-layer:${encodeURIComponent(layer.layer_id)}`,
        ) ?? null
      : null;
  const maxNativeLayerCells = (context.fdmMultilayerLayout?.layers ?? []).reduce(
    (highest, layer) => Math.max(highest, layer.active_cell_count ?? 0),
    0,
  );
  const densityMax = targetNativeLayer
    ? Math.max(1, targetNativeLayer.active_cell_count)
    : Math.max(
        4096,
        maxNativeLayerCells,
        state?.sampling?.max_glyphs ?? 0,
        density,
      );
  const component = state?.field_component ?? state?.quantity?.field_component ?? "3D";
  const toggleCommandId = target
    ? RIBBON_VISUALIZATION_PATCH_TARGET_COMMAND
    : RIBBON_VISUALIZATION_PATCH_DEFAULTS_COMMAND;
  const toggleCommandInput = (checked: boolean) =>
    target
      ? visualizationTargetCommandInput(
          target,
          withVisibleIfEnabling(settings.visible, checked, {
            vectorsVisible: checked,
          }),
        )
      : visualizationDefaultsCommandInput(
          { vectorsVisible: checked },
          GLOBAL_OBJECT_TARGET_KINDS,
          { clearConflictingOverrides: true },
        );
  const targetPatchInput = (patch: VisualizationTargetPatch) =>
    target
      ? visualizationTargetCommandInput(target, patch)
      : visualizationDefaultsCommandInput(patch, GLOBAL_OBJECT_TARGET_KINDS, {
          clearConflictingOverrides: true,
        });

  return {
    id: "view-vectors",
    icon: icon(Zap),
    label: "Vectors",
    active: visible,
    splitButton: true,
    commandId: toggleCommandId,
    commandInput: toggleCommandInput(!visible),
    iconColor: "text-cyan-300",
    disabled: !target && !context.api && !context.visualization,
    tooltip: target
      ? `${visible ? "Hide" : "Show"} field vectors on ${summary.label} (click arrow for options)`
      : `${visible ? "Hide" : "Show"} field vectors on All Objects (click arrow for options)`,
    menu: [
      {
        type: "label",
        id: "vectors:header",
        label: target ? `Field arrows · ${summary.label}` : "Field arrows · All Objects",
        badge: visible ? "on" : "off",
      },
      {
        type: "checkbox",
        id: "vectors:visible",
        label: target
          ? `Show vectors (${summary.label})`
          : "Show vectors / field arrows",
        checked: visible,
        commandId: toggleCommandId,
        commandInput: (checked: boolean) => toggleCommandInput(checked),
      },
      {
        type: "slider",
        id: "vectors:density",
        label: "Vector glyph budget",
        value: density,
        min: 0,
        max: densityMax,
        step: 1,
        disabled: !target && !context.api,
        commandId: target
          ? RIBBON_VISUALIZATION_PATCH_TARGET_COMMAND
          : RIBBON_VISUALIZATION_PATCH_DEFAULTS_COMMAND,
        commandInput: (value: number) =>
          targetPatchInput({ vectorBudget: value }),
      },
      {
        type: "radio-group",
        id: "vectors:geometry-scope",
        label: "Arrow extent",
        value: objectVectorScope,
        items: GEOMETRY_SCOPE_ITEMS,
        disabled: !target && !context.api,
        commandId: target
          ? RIBBON_VISUALIZATION_PATCH_TARGET_COMMAND
          : RIBBON_VISUALIZATION_PATCH_DEFAULTS_COMMAND,
        commandInput: (value: string) =>
          targetPatchInput({
            geometryScope: value as VisualizationGeometryScope,
          }),
      },
      {
        type: "submenu",
        id: "vectors:placement",
        label: "Arrow placement",
        disabled: !target && !context.api,
        nodes: [
          {
            type: "checkbox",
            id: "vectors:centered-anchor",
            label: "Center arrows on mesh nodes",
            checked: settings.vectorCenteringEnabled,
            commandId: target
              ? RIBBON_VISUALIZATION_PATCH_TARGET_COMMAND
              : RIBBON_VISUALIZATION_PATCH_DEFAULTS_COMMAND,
            commandInput: (checked: boolean) =>
              targetPatchInput({
                vectorCenteringEnabled: checked,
              }),
          },
          ...(!isAirbox
            ? [
                {
                  type: "checkbox" as const,
                  id: "vectors:surface-offset",
                  label: "Lift surface arrows",
                  checked: settings.vectorSurfaceOffsetEnabled,
                  commandId: target
                    ? RIBBON_VISUALIZATION_PATCH_TARGET_COMMAND
                    : RIBBON_VISUALIZATION_PATCH_DEFAULTS_COMMAND,
                  commandInput: (checked: boolean) =>
                    targetPatchInput({
                      vectorSurfaceOffsetEnabled: checked,
                    }),
                },
                {
                  type: "slider" as const,
                  id: "vectors:surface-offset-scale",
                  label: "Surface lift amount",
                  value: settings.vectorSurfaceOffsetScale,
                  min: 0.01,
                  max: 1,
                  step: 0.01,
                  disabled:
                    (!target && !context.api) || !settings.vectorSurfaceOffsetEnabled,
                  commandId: target
                    ? RIBBON_VISUALIZATION_PATCH_TARGET_COMMAND
                    : RIBBON_VISUALIZATION_PATCH_DEFAULTS_COMMAND,
                  commandInput: (value: number) =>
                    targetPatchInput({
                      vectorSurfaceOffsetScale: value,
                    }),
                },
              ]
            : []),
        ],
      },
      {
        type: "radio-group",
        id: "vectors:component",
        label: "Vector component",
        value: component,
        items: VECTOR_COMPONENT_ITEMS,
        disabled: !context.api,
        commandId: RIBBON_VISUALIZATION_PATCH_STATE_COMMAND,
        commandInput: (value: string) =>
          visualizationStateCommandInput(
            value === "3D"
              ? {
                  field_component: null,
                  quantity: { field_component: null },
                }
              : {
                  field_component: value as FieldComponentPatch,
                  quantity: { field_component: value as FieldComponentPatch },
                },
          ),
      },
      {
        type: "submenu",
        id: "vectors:size",
        label: "Arrow size",
        disabled: !target && !context.api,
        nodes: [
          {
            type: "slider",
            id: "vectors:length",
            label: "Length scale",
            value: target ? settings.vectorLengthScale : vectorStyle?.length_scale ?? 1,
            min: 0.2,
            max: 4,
            step: 0.1,
            commandId: target
              ? RIBBON_VISUALIZATION_PATCH_TARGET_COMMAND
              : RIBBON_VISUALIZATION_PATCH_DEFAULTS_COMMAND,
            commandInput: (value: number) =>
              targetPatchInput({
                vectorLengthScale: value,
              }),
          },
          {
            type: "slider",
            id: "vectors:thickness",
            label: "Thickness",
            value: target ? settings.vectorThickness : vectorStyle?.thickness ?? 1,
            min: 0.2,
            max: 4,
            step: 0.1,
            commandId: target
              ? RIBBON_VISUALIZATION_PATCH_TARGET_COMMAND
              : RIBBON_VISUALIZATION_PATCH_DEFAULTS_COMMAND,
            commandInput: (value: number) =>
              targetPatchInput({
                vectorThickness: value,
              }),
          },
          {
            type: "slider",
            id: "vectors:alpha",
            label: "Alpha",
            value: target
              ? settings.vectorAlphaPercent / 100
              : vectorStyle?.alpha ?? 0.9,
            min: 0,
            max: 1,
            step: 0.05,
            commandId: target
              ? RIBBON_VISUALIZATION_PATCH_TARGET_COMMAND
              : RIBBON_VISUALIZATION_PATCH_DEFAULTS_COMMAND,
            commandInput: (value: number) =>
              targetPatchInput({
                vectorAlphaPercent: Math.round(value * 100),
              }),
          },
        ],
      },
      {
        type: "radio-group",
        id: "vectors:domain",
        label: "Vector domain",
        value: vectorLayer?.domain ?? "auto",
        items: [
          { value: "auto", label: "Auto" },
          { value: "magnetic_only", label: "Magnetic objects only" },
          { value: "full_domain", label: "Full domain" },
          { value: "airbox_only", label: "Airbox only" },
        ],
        disabled: !context.api,
        commandId: RIBBON_VISUALIZATION_PATCH_STATE_COMMAND,
        commandInput: (value: string) =>
          visualizationStateCommandInput({
            layers: { vectors: { domain: value as VectorLayerDomainPatch } },
          }),
      },
      {
        type: "radio-group",
        id: "vectors:colors",
        label: "Vector colors",
        value: target ? settings.vectorColorMode : vectorStyle?.color_mode ?? "orientation",
        items: VECTOR_COLOR_ITEMS,
        disabled: !target && !context.api,
        commandId: target
          ? RIBBON_VISUALIZATION_PATCH_TARGET_COMMAND
          : RIBBON_VISUALIZATION_PATCH_DEFAULTS_COMMAND,
        commandInput: (value: string) =>
          targetPatchInput({
            vectorColorMode: value as VisualizationColorMode,
          }),
      },
      {
        type: "color",
        id: "vectors:mono-color",
        label: "Monochrome vector color",
        value: target
          ? settings.vectorMonoColor
          : vectorStyle?.mono_color ?? "var(--fm-accent)",
        disabled: !target,
        ...(target
          ? {
              commandId: RIBBON_VISUALIZATION_PATCH_TARGET_COMMAND,
              commandInput: (value: string) =>
                visualizationTargetCommandInput(target, {
                  vectorColorMode: "monochrome",
                  vectorMonoColor: value,
                }),
            }
          : {}),
      },
    ],
  };
}

function buildMeshViewAction(
  context: RibbonBuildContext,
): RibbonTabContent["groups"][number]["actions"][number] {
  const layers = context.visualizationState?.layers;
  const meshMode = resolveMeshRenderMode({
    pointsVisible: layers?.points?.visible ?? false,
    shaderVisible: layers?.surface?.visible ?? true,
    wireframeVisible: layers?.wireframe?.visible ?? false,
  });
  const surfaceOpacityPercent = layerOpacityPercent(
    layers?.surface?.opacity ??
      layers?.wireframe?.opacity ??
      layers?.points?.opacity ??
      1,
  );
  const commandContext = context.commandContext ?? { source: "ribbon" as const };
  const trimEnabled = Boolean(
    context.commands?.isActive("viewport-3d.trim-toggle", commandContext),
  );
  const peelEnabled = Boolean(
    context.commands?.isActive(
      "viewport-3d.dynamic-camera-peel-toggle",
      commandContext,
    ),
  );
  const trimAxisActive = (axis: "x" | "y" | "z") =>
    Boolean(
      context.commands?.isActive("viewport-3d.trim-toggle-axis", {
        ...commandContext,
        input: { axis },
      }),
    );
  const trimOpenIn2DEnabled = Boolean(
    context.commands?.isEnabled("viewport-3d.trim-open-in-2d", commandContext),
  );
  return {
    id: "view-render-layers",
    icon: icon(Layers3),
    label: "Mesh View",
    iconColor: "text-emerald-300",
    disabled: !context.api,
    menu: [
      {
        type: "radio-group",
        id: "layers:mesh-mode",
        label: "Mesh render mode",
        value: meshMode,
        items: MESH_RENDER_ITEMS,
        disabled: !context.api,
        commandId: RIBBON_VISUALIZATION_PATCH_STATE_COMMAND,
        commandInput: (value: string) =>
          visualizationStateCommandInput(
            meshRenderModeVisualizationPatch(value as VisualizationRenderMode),
          ),
      },
      {
        type: "slider",
        id: "layers:opacity",
        label: "Mesh opacity",
        value: surfaceOpacityPercent,
        min: 0,
        max: 100,
        step: 1,
        unit: "%",
        disabled: !context.api,
        commandId: RIBBON_VISUALIZATION_PATCH_STATE_COMMAND,
        commandInput: (value: number) => {
          const opacity = percentToLayerOpacity(value);
          return visualizationStateCommandInput({
            layers: {
              points: { opacity },
              surface: { opacity },
              wireframe: { opacity },
            },
          });
        },
      },
      {
        type: "submenu",
        id: "layers:trim",
        label: "3D trim",
        nodes: [
          {
            type: "checkbox",
            id: "trim:enabled",
            label: "TRIM enabled",
            checked: trimEnabled,
            commandId: "viewport-3d.trim-toggle",
          },
          {
            type: "checkbox",
            id: "trim:camera-peel",
            label: "Dynamic camera peel",
            checked: peelEnabled,
            commandId: "viewport-3d.dynamic-camera-peel-toggle",
          },
          {
            type: "item",
            id: "trim:open-in-2d",
            label: "Inspect slice in 2D View",
            disabled: !trimOpenIn2DEnabled,
            commandId: "viewport-3d.trim-open-in-2d",
          },
          { type: "separator", id: "trim:s-presets" },
          {
            type: "item",
            id: "trim:preset-half-x",
            label: "Half X",
            commandId: "viewport-3d.trim-preset-half-x",
          },
          {
            type: "item",
            id: "trim:preset-half-y",
            label: "Half Y",
            commandId: "viewport-3d.trim-preset-half-y",
          },
          {
            type: "item",
            id: "trim:preset-half-z",
            label: "Half Z",
            commandId: "viewport-3d.trim-preset-half-z",
          },
          {
            type: "item",
            id: "trim:preset-octant",
            label: "Octant cutaway",
            commandId: "viewport-3d.trim-preset-octant",
          },
          { type: "separator", id: "trim:s0" },
          ...(["x", "y", "z"] as const).flatMap((axis, idx) => {
            const labelAxis = axis.toUpperCase();
            const axisActive = trimAxisActive(axis);
            return [
              {
                type: "label" as const,
                id: `trim:${axis}:label`,
                label: `${labelAxis} axis`,
                badge: axisActive ? "on" : "off",
              },
              {
                type: "checkbox" as const,
                id: `trim:${axis}:enabled`,
                label: `${labelAxis} trim`,
                checked: axisActive,
                commandId: "viewport-3d.trim-toggle-axis",
                commandInput: () => ({ axis }),
              },
              {
                type: "slider" as const,
                id: `trim:${axis}:min`,
                label: `${labelAxis} min`,
                value: 0,
                min: 0,
                max: 100,
                step: 1,
                unit: "%",
                commandId: "viewport-3d.trim-set-box-bound",
                commandInput: (value: number) => ({
                  axis,
                  bound: "min",
                  percent: value,
                }),
              },
              {
                type: "slider" as const,
                id: `trim:${axis}:max`,
                label: `${labelAxis} max`,
                value: 100,
                min: 0,
                max: 100,
                step: 1,
                unit: "%",
                commandId: "viewport-3d.trim-set-box-bound",
                commandInput: (value: number) => ({
                  axis,
                  bound: "max",
                  percent: value,
                }),
              },
              {
                type: "item" as const,
                id: `trim:${axis}:reset`,
                label: `Reset ${labelAxis}`,
                commandId: "viewport-3d.trim-reset-axis",
                commandInput: { axis },
              },
              ...(idx < 2
                ? [{ type: "separator" as const, id: `trim:${axis}:sep` }]
                : []),
            ];
          }),
          { type: "separator", id: "trim:s1" },
          {
            type: "item",
            id: "trim:reset-all",
            label: "Reset all",
            commandId: "viewport-3d.trim-reset",
          },
        ],
      },
    ],
  };
}

function meshRenderModeVisualizationPatch(
  renderMode: VisualizationRenderMode,
): VisualizationStatePatch {
  const patch = renderModePatch(renderMode);
  return {
    layers: {
      points: { visible: patch.pointsVisible ?? false },
      surface: { visible: patch.shaderVisible ?? false },
      wireframe: { visible: patch.wireframeVisible ?? false },
    },
  };
}

function resolveMeshRenderMode({
  pointsVisible,
  shaderVisible,
  wireframeVisible,
}: {
  pointsVisible: boolean;
  shaderVisible: boolean;
  wireframeVisible: boolean;
}): VisualizationRenderMode {
  if (pointsVisible && !shaderVisible && !wireframeVisible) return "points";
  if (!shaderVisible && wireframeVisible) return "wireframe";
  if (shaderVisible && wireframeVisible) return "surface+edges";
  return "surface";
}

function buildClipAction(
  context: RibbonBuildContext,
): RibbonTabContent["groups"][number]["actions"][number] {
  const clip = context.visualizationState?.clip ?? {
    axis: "z" as ClipAxis,
    enabled: false,
    flipped: false,
    position_percent: 50,
  };

  return {
    id: "view-selected-clip",
    icon: icon(Scissors),
    label: "Clip",
    active: clip.enabled,
    iconColor: "text-orange-300",
    disabled: !context.api,
    menu: [
      {
        type: "label",
        id: "selected-clip:header",
        label: "Global clip",
        badge: clip.enabled ? "on" : "off",
      },
      {
        type: "checkbox",
        id: "selected-clip:enabled",
        label: "Clip on/off",
        checked: clip.enabled,
        disabled: !context.api,
        commandId: RIBBON_VISUALIZATION_PATCH_STATE_COMMAND,
        commandInput: (enabled: boolean) =>
          visualizationStateCommandInput({ clip: { enabled } }),
      },
      {
        type: "item",
        id: "selected-clip:create-planar-monitor",
        label: "Create planar monitor from clip",
        disabled: !context.api || !clip.enabled,
        tooltip: !context.api
          ? "Visualization API is unavailable."
          : !clip.enabled
            ? "Enable the clip plane before creating a planar monitor from it."
            : undefined,
        commandId: "planar-monitor.create",
        commandInput: { intent: { source: "clip" } },
      },
      {
        type: "radio-group",
        id: "selected-clip:axis",
        label: "Plane",
        value: clip.axis,
        items: CLIP_AXIS_ITEMS,
        disabled: !context.api,
        commandId: RIBBON_VISUALIZATION_PATCH_STATE_COMMAND,
        commandInput: (axis: string) =>
          visualizationStateCommandInput({
            clip: { axis: axis as ClipAxis, enabled: true },
          }),
      },
      {
        type: "slider",
        id: "selected-clip:position",
        label: "Position",
        value: Math.min(100, Math.max(0, clip.position_percent)),
        min: 0,
        max: 100,
        step: 0.5,
        unit: "%",
        disabled: !context.api,
        commandId: RIBBON_VISUALIZATION_PATCH_STATE_COMMAND,
        commandInput: (positionPercent: number) =>
          visualizationStateCommandInput({
            clip: {
              enabled: true,
              position_percent: positionPercent,
            },
          }),
      },
      {
        type: "checkbox",
        id: "selected-clip:flipped",
        label: "Flip clipped side",
        checked: clip.flipped,
        disabled: !context.api,
        commandId: RIBBON_VISUALIZATION_PATCH_STATE_COMMAND,
        commandInput: (flipped: boolean) =>
          visualizationStateCommandInput({
            clip: { enabled: true, flipped },
          }),
      },
      { type: "separator", id: "selected-clip:presets-separator" },
      {
        type: "item",
        id: "selected-clip:mid-xy",
        label: "Mid XY",
        disabled: !context.api,
        commandId: RIBBON_VISUALIZATION_PATCH_STATE_COMMAND,
        commandInput: visualizationStateCommandInput({
          clip: { axis: "z", enabled: true, position_percent: 50 },
        }),
      },
      {
        type: "item",
        id: "selected-clip:mid-xz",
        label: "Mid XZ",
        disabled: !context.api,
        commandId: RIBBON_VISUALIZATION_PATCH_STATE_COMMAND,
        commandInput: visualizationStateCommandInput({
          clip: { axis: "y", enabled: true, position_percent: 50 },
        }),
      },
      {
        type: "item",
        id: "selected-clip:mid-yz",
        label: "Mid YZ",
        disabled: !context.api,
        commandId: RIBBON_VISUALIZATION_PATCH_STATE_COMMAND,
        commandInput: visualizationStateCommandInput({
          clip: { axis: "x", enabled: true, position_percent: 50 },
        }),
      },
    ],
  };
}

function layerOpacityPercent(opacity: number): number {
  return Math.round(percentToLayerOpacity(opacity * 100) * 100);
}

function percentToLayerOpacity(percent: number): number {
  return Math.max(0, Math.min(1, percent / 100));
}

function buildAirboxAction(
  context: RibbonBuildContext,
): RibbonTabContent["groups"][number]["actions"][number] {
  const { commandContext, visualizationSnapshot } = context;
  const targetVisualization = resolveTargetVisualization({
    snapshot: visualizationSnapshot,
    target: AIRBOX_VISUALIZATION_TARGET,
    visualizationState: context.visualizationState,
  });
  const settings = targetVisualization.settings;
  const effectiveSettings = targetVisualization.effectiveSettings;
  const passControlsDisabled = !settings.visible;
  const renderMode = settings.shaderVisible
    ? settings.renderMode
    : settings.pointsVisible
      ? "points"
      : settings.wireframeVisible
        ? "wireframe"
        : "off";

  return {
    id: "view-airbox",
    icon: icon(Box),
    label: "Airbox",
    iconColor: "text-blue-300",
    disabled: false,
    menu: [
      {
        type: "label",
        id: "airbox:header",
        label: "Airbox display",
        badge: settings.visible ? "visible" : "hidden",
      },
      {
        type: "checkbox",
        id: "airbox:visible",
        label: "Airbox on/off",
        checked: settings.visible,
        disabled: false,
        commandId: RIBBON_VISUALIZATION_PATCH_AIRBOX_COMMAND,
        commandInput: (checked: boolean) => visualizationAirboxCommandInput({ visible: checked }),
      },
      {
        type: "radio-group",
        id: "airbox:render-mode",
        label: "Geometry",
        value: renderMode,
        items: [
          { value: "wireframe", label: "Wireframe" },
          { value: "points", label: "Points" },
          { value: "off", label: "Off" },
        ],
        disabled: passControlsDisabled,
        commandId: RIBBON_VISUALIZATION_PATCH_AIRBOX_COMMAND,
        commandInput: (value: string) =>
          visualizationAirboxCommandInput(
            value === "off"
              ? {
                  pointsVisible: false,
                  shaderVisible: false,
                  wireframeVisible: false,
                }
              : renderModePatch(value as VisualizationRenderMode),
          ),
      },
      {
        type: "radio-group",
        id: "airbox:extent",
        label: "Extent",
        value: settings.geometryScope,
        items: GEOMETRY_SCOPE_ITEMS,
        disabled: passControlsDisabled,
        commandId: RIBBON_VISUALIZATION_PATCH_AIRBOX_COMMAND,
        commandInput: (value: string) =>
          visualizationAirboxCommandInput({
            geometryScope: value as VisualizationGeometryScope,
          }),
      },
      { type: "separator", id: "airbox:s-vectors" },
      {
        type: "label",
        id: "airbox:vectors-section",
        label: "Vectors",
        badge: effectiveSettings.vectorsVisible ? "on" : "off",
      },
      {
        type: "checkbox",
        id: "airbox:vectors",
        label: "Vectors on/off",
        checked: effectiveSettings.vectorsVisible,
        disabled: passControlsDisabled,
        commandId: RIBBON_VISUALIZATION_PATCH_AIRBOX_COMMAND,
        commandInput: (checked: boolean) =>
          visualizationAirboxCommandInput({ vectorsVisible: checked }),
      },
      {
        type: "submenu",
        id: "airbox:vectors-submenu",
        label: "Airbox vectors",
        nodes: [
          {
            type: "slider",
            id: "airbox:vectors-density",
            label: "Density / Every N",
            value: settings.vectorBudget,
            min: 8,
            max: 4096,
            step: 8,
            commandId: RIBBON_VISUALIZATION_PATCH_AIRBOX_COMMAND,
            commandInput: (value: number) =>
              visualizationAirboxCommandInput({ vectorBudget: value }),
          },
          {
            type: "slider",
            id: "airbox:vectors-length",
            label: "Length scale",
            value: settings.vectorLengthScale,
            min: 0.2,
            max: 4,
            step: 0.1,
            commandId: RIBBON_VISUALIZATION_PATCH_AIRBOX_COMMAND,
            commandInput: (value: number) =>
              visualizationAirboxCommandInput({ vectorLengthScale: value }),
          },
          {
            type: "slider",
            id: "airbox:vectors-thickness",
            label: "Thickness",
            value: settings.vectorThickness,
            min: 0.2,
            max: 4,
            step: 0.1,
            commandId: RIBBON_VISUALIZATION_PATCH_AIRBOX_COMMAND,
            commandInput: (value: number) =>
              visualizationAirboxCommandInput({ vectorThickness: value }),
          },
          {
            type: "slider",
            id: "airbox:vectors-alpha",
            label: "Alpha",
            value: settings.vectorAlphaPercent / 100,
            min: 0,
            max: 1,
            step: 0.05,
            commandId: RIBBON_VISUALIZATION_PATCH_AIRBOX_COMMAND,
            commandInput: (value: number) =>
              visualizationAirboxCommandInput({ vectorAlphaPercent: value * 100 }),
          },
        ],
      },
      {
        type: "submenu",
        id: "airbox:vector-colors",
        label: "Airbox vector colors",
        nodes: [
          {
            type: "radio-group",
            id: "airbox:vector-coloring",
            label: "Vector colors",
            value: settings.vectorColorMode,
            items: VECTOR_COLOR_ITEMS,
            commandId: RIBBON_VISUALIZATION_PATCH_AIRBOX_COMMAND,
            commandInput: (value: string) =>
              visualizationAirboxCommandInput({
                vectorColorMode: value as VisualizationColorMode,
              }),
          },
          {
            type: "color",
            id: "airbox:vector-mono-color",
            label: "Monochrome vector color",
            value: settings.vectorMonoColor,
            commandId: RIBBON_VISUALIZATION_PATCH_AIRBOX_COMMAND,
            commandInput: (value: string) =>
              visualizationAirboxCommandInput({ vectorMonoColor: value }),
          },
        ],
      },
      { type: "separator", id: "airbox:s-visible" },
      {
        type: "slider",
        id: "airbox:opacity",
        label: "Opacity",
        value: settings.surfaceOpacityPercent,
        min: 0,
        max: 100,
        step: 1,
        unit: "%",
        commandId: RIBBON_VISUALIZATION_PATCH_AIRBOX_COMMAND,
        commandInput: (value: number) =>
          visualizationAirboxCommandInput({ surfaceOpacityPercent: value }),
      },
      { type: "separator", id: "airbox:s0" },
      {
        type: "item",
        id: "airbox:focus",
        label: "Focus airbox",
        disabled: !commandContext?.selection,
        commandId: RIBBON_SELECTION_FOCUS_AIRBOX_COMMAND,
      },
      {
        type: "item",
        id: "airbox:reset",
        label: "Reset airbox display",
        commandId: RIBBON_VISUALIZATION_RESET_AIRBOX_COMMAND,
      },
    ],
  };
}

function buildDimensionFrameAction({
  commandContext = { source: "ribbon" },
  commands,
  visualization,
}: RibbonBuildContext): RibbonTabContent["groups"][number]["actions"][number] {
  const objectSettings = visualization.getDefaultSettings("object");
  const partSettings = visualization.getDefaultSettings("part");
  const objectFrameVisible =
    objectSettings.boundsVisible && partSettings.boundsVisible;
  const dimensionMode =
    activeCommandValue(commands, commandContext, [
      ["viewport-3d.dimension-frame-floor", "floor"],
      ["viewport-3d.dimension-frame-cage", "cage"],
      ["viewport-3d.dimension-frame-off", "off"],
    ]) ?? "floor";
  const annotation =
    activeCommandValue(commands, commandContext, [
      ["viewport-3d.dimension-annotation-ticks", "ticks"],
      ["viewport-3d.dimension-annotation-extents", "extents"],
      ["viewport-3d.dimension-annotation-both", "both"],
    ]) ?? "ticks";
  const gridDensity =
    activeCommandValue(commands, commandContext, [
      ["viewport-3d.dimension-density-auto", "auto"],
      ["viewport-3d.dimension-density-coarse", "coarse"],
      ["viewport-3d.dimension-density-fine", "fine"],
    ]) ?? "auto";
  const scaleUnit =
    activeCommandValue(commands, commandContext, [
      ["viewport-3d.scale-unit-auto", "auto"],
      ["viewport-3d.scale-unit-nm", "nm"],
      ["viewport-3d.scale-unit-um", "um"],
      ["viewport-3d.scale-unit-mm", "mm"],
      ["viewport-3d.scale-unit-m", "m"],
    ]) ?? "auto";
  const scaleLabelsVisible = commands?.get("viewport-3d.scale-labels-toggle")
    ? commands.isActive("viewport-3d.scale-labels-toggle", commandContext)
    : true;

  return {
    id: "view-dimension-frame",
    icon: icon(Ruler),
    label: "Frame",
    active: dimensionMode !== "off" || objectFrameVisible,
    iconColor: "text-emerald-300",
    menu: [
      {
        type: "radio-group",
        id: "frame:dimension-mode",
        label: "Dimension grid",
        value: dimensionMode,
        items: [
          {
            commandId: "viewport-3d.dimension-frame-floor",
            value: "floor",
            label: "Floor",
          },
          {
            commandId: "viewport-3d.dimension-frame-cage",
            value: "cage",
            label: "Floor + vertical",
          },
          {
            commandId: "viewport-3d.dimension-frame-off",
            value: "off",
            label: "Off",
          },
        ],
      },
      {
        type: "radio-group",
        id: "frame:annotation",
        label: "Annotations",
        value: annotation,
        items: [
          {
            commandId: "viewport-3d.dimension-annotation-ticks",
            value: "ticks",
            label: "Tick scales",
          },
          {
            commandId: "viewport-3d.dimension-annotation-extents",
            value: "extents",
            label: "Overall size",
          },
          {
            commandId: "viewport-3d.dimension-annotation-both",
            value: "both",
            label: "Both",
          },
        ],
      },
      {
        type: "radio-group",
        id: "frame:grid-density",
        label: "Grid density",
        value: gridDensity,
        items: [
          {
            commandId: "viewport-3d.dimension-density-auto",
            value: "auto",
            label: "Auto",
          },
          {
            commandId: "viewport-3d.dimension-density-coarse",
            value: "coarse",
            label: "Coarse",
          },
          {
            commandId: "viewport-3d.dimension-density-fine",
            value: "fine",
            label: "Fine",
          },
        ],
      },
      {
        type: "checkbox",
        id: "frame:scale-labels",
        label: "Scale labels",
        checked: scaleLabelsVisible,
        commandId: "viewport-3d.scale-labels-toggle",
      },
      {
        type: "radio-group",
        id: "frame:scale-unit",
        label: "Scale unit",
        value: scaleUnit,
        items: [
          {
            commandId: "viewport-3d.scale-unit-auto",
            value: "auto",
            label: "Auto",
          },
          {
            commandId: "viewport-3d.scale-unit-nm",
            value: "nm",
            label: "nm",
          },
          {
            commandId: "viewport-3d.scale-unit-um",
            value: "um",
            label: "um",
          },
          {
            commandId: "viewport-3d.scale-unit-mm",
            value: "mm",
            label: "mm",
          },
          {
            commandId: "viewport-3d.scale-unit-m",
            value: "m",
            label: "m",
          },
        ],
      },
      { type: "separator", id: "frame:display-separator" },
      {
        type: "checkbox",
        id: "frame:object-bounds",
        label: "Object frame",
        checked: objectFrameVisible,
        disabled: false,
        commandId: RIBBON_VISUALIZATION_PATCH_DEFAULTS_COMMAND,
        commandInput: (checked: boolean) =>
          visualizationDefaultsCommandInput({ boundsVisible: checked }),
      },
    ],
  };
}

function buildSelectedVisualizationGroup(
  context: RibbonBuildContext,
): RibbonTabContent["groups"][number] {
  const { selection, visualizationSnapshot } = context;
  const target = resolveRibbonVisualizationTarget(context);
  const targetCapabilities = target
    ? visualizationTargetCapabilities(target, target.kind === "airbox" &&
        visualizationSnapshot.artifactFieldSelection?.quantityId === "H_ant" &&
        visualizationSnapshot.artifactFieldSelection.carrierScopeKind === "full")
    : null;
  const isAirboxLikeTarget =
    target?.kind === "airbox" ||
    (target ? isFdmUniverseOutsideSupportTarget(target) : false);
  const inheritedRegionSettings =
    target?.kind === "region" && selection.objectId
      ? resolveTargetVisualization({
          snapshot: visualizationSnapshot,
          target: {
            id: selection.objectId,
            kind: "object",
            label: selection.label ?? selection.objectId,
          },
          visualizationState: context.visualizationState,
        }).settings
      : undefined;
  const targetVisualization = target
    ? resolveTargetVisualization({
        inheritedSettings: inheritedRegionSettings,
        snapshot: visualizationSnapshot,
        target,
        visualizationState: context.visualizationState,
      })
    : null;
  const settings = targetVisualization?.settings ?? null;
  const effectiveSettings = targetVisualization?.effectiveSettings ?? null;
  const passControlsDisabled = !settings?.visible;
  const enabled = Boolean(target && settings);
  const targetLabel = target
    ? displayLabelForVisualizationTarget(target)
    : "No selection";
  const targetBadge = target?.kind ?? "none";
  const targetDefaults =
    target?.kind === "airbox"
      ? DEFAULT_AIRBOX_VISUALIZATION
      : DEFAULT_OBJECT_VISUALIZATION;
  const targetOverride = targetVisualization?.override ?? null;
  const hasSurfaceColorOverride = Boolean(
    targetOverride &&
      ("surfaceColorSource" in targetOverride ||
        "shaderColorMode" in targetOverride),
  );
  const selectedSurfaceColorSource = hasSurfaceColorOverride
    ? settings?.surfaceColorSource ?? targetDefaults.surfaceColorSource
    : "inherit";
  const selectedFieldStatus = surfaceFieldStatus(
    settings?.surfaceColorSource ?? targetDefaults.surfaceColorSource,
    context.sessionStatus,
    context.fieldCatalog,
  );
  const selectedQuantityId = normalizeQuantityIdOrDefault(
    settings?.activeQuantityId ??
      (isAirboxLikeTarget
        ? DEFAULT_AIRBOX_VISUALIZATION.activeQuantityId
        : context.visualizationState?.quantity?.active_quantity_id ??
          context.visualizationState?.active_quantity_id),
  );
  const selectedQuantityItems = quantityItemsForVisualizationTarget(
    selectedQuantityId,
    isAirboxLikeTarget ? "airbox" : target?.kind,
    context.fieldCatalog,
    context.quantityCatalog,
  );
  const targetQuantityPatch = (value: string): VisualizationTargetPatch => {
    const activeQuantityId = normalizeQuantityIdOrDefault(value);
    const surfaceColorSource = defaultSurfaceColorSourceForQuantity(
      activeQuantityId,
      settings?.vectorColorMode ?? targetDefaults.vectorColorMode,
    );
    return {
      activeQuantityId,
      ...(isScalarSpatialQuantityId(activeQuantityId) ||
      settings?.surfaceColorSource === "colormap"
        ? { surfaceColorSource }
        : {}),
    };
  };
  const selectedVectorScope =
    targetVisualization?.override?.geometryScope ??
    (target
      ? visualizationSnapshot.defaults[target.kind]?.geometryScope
      : undefined) ??
    "full";
  const selectedRenderMode = settings?.shaderVisible
    ? settings?.renderMode ?? "surface"
    : settings?.pointsVisible
      ? "points"
      : settings?.wireframeVisible
        ? "wireframe"
        : "off";
  const revision = targetVisualization?.revision ?? `${visualizationSnapshot.version}`;

  return {
    id: "view-selected-display",
    title: "Selected Display",
    subtitle: target ? targetLabel : "Select a target",
    tone: "selection",
    actions: [
      {
        id: "view-selected-texture",
        icon: icon(Sparkles),
        label: "Coloring",
        iconColor: "text-teal-300",
        disabled: !enabled,
        menu: [
          {
            type: "label",
            id: "selected-texture:header",
            label: "Selected coloring",
            badge: targetBadge,
          },
          {
            type: "status",
            id: "selected-texture:state",
            label: "Target",
            value: targetLabel,
          },
          {
            type: "radio-group",
            id: "selected-texture:quantity",
            label: "Quantity source",
            value: selectedQuantityId,
            items: selectedQuantityItems,
            disabled: !enabled || !target,
            commandId: RIBBON_VISUALIZATION_PATCH_TARGET_COMMAND,
            commandInput: (value: string) =>
              target
                ? visualizationTargetCommandInput(target, targetQuantityPatch(value))
                : value,
          },
          ...(isAirboxLikeTarget ? [] : [{
            type: "checkbox",
            id: "selected-texture:visible",
            label: "Surface on/off",
            checked: effectiveSettings?.shaderVisible ?? false,
            disabled: !enabled || passControlsDisabled,
            commandId: "visualization.target.set-surface-visible",
            commandInput: (checked: boolean) => checked,
          } as RibbonMenuNode]),
          ...(isAirboxLikeTarget ? [] : [{
            type: "radio-group",
            id: "selected-texture:surface-coloring",
            label: "Color source",
            value: selectedSurfaceColorSource,
            items: SELECTED_SURFACE_COLOR_SOURCE_ITEMS,
            disabled:
              !enabled ||
              passControlsDisabled ||
              !effectiveSettings?.shaderVisible,
            commandId: "visualization.target.set-surface-color-source",
            commandInput: (value: unknown) => value,
          } as RibbonMenuNode]),
          ...(isAirboxLikeTarget ? [] : [{
            type: "color",
            id: "selected-texture:solid-color",
            label: "Solid color",
            value: settings?.shaderMonoColor ?? targetDefaults.shaderMonoColor,
            disabled:
              !enabled ||
              passControlsDisabled ||
              !effectiveSettings?.shaderVisible,
            commandId: "visualization.target.set-shader-mono-color",
            commandInput: (value: unknown) => value,
          } as RibbonMenuNode]),
          ...(isAirboxLikeTarget ? [] : [{
            type: "status",
            id: "selected-texture:field-status",
            label: "Field status",
            tone: selectedFieldStatus.tone,
            value: selectedFieldStatus.value,
          } as RibbonMenuNode]),
          { type: "separator", id: "selected-texture:vectors-separator" },
          {
            type: "checkbox",
            id: "selected-texture:vectors",
            label: "Vectors on/off",
            checked: effectiveSettings?.vectorsVisible ?? false,
            disabled: !enabled || passControlsDisabled,
            commandId: "visualization.target.set-vectors-visible",
            commandInput: (checked: boolean) => checked,
          },
          {
            type: "radio-group",
            id: "selected-texture:vector-scope",
            label: "Vector extent",
            value: selectedVectorScope,
            items: GEOMETRY_SCOPE_ITEMS.map((item) => ({
              ...item,
            })),
            disabled:
              !enabled ||
              passControlsDisabled ||
              !effectiveSettings?.vectorsVisible,
            commandId: "visualization.target.set-geometry-scope",
            commandInput: (value: unknown) => value,
          },
          {
            type: "radio-group",
            id: "selected-texture:vector-coloring",
            label: "Vector coloring",
            value: settings?.vectorColorMode ?? "orientation",
            items: VECTOR_COLOR_ITEMS.map((item) => ({
              ...item,
            })),
            disabled:
              !enabled ||
              passControlsDisabled ||
              !effectiveSettings?.vectorsVisible,
            commandId: "visualization.target.set-vector-color-mode",
            commandInput: (value: unknown) => value,
          },
          {
            type: "color",
            id: "selected-texture:vector-mono-color",
            label: "Vector mono color",
            value: settings?.vectorMonoColor ?? targetDefaults.vectorMonoColor,
            disabled:
              !enabled ||
              passControlsDisabled ||
              !effectiveSettings?.vectorsVisible,
            commandId: "visualization.target.set-vector-mono-color",
            commandInput: (value: unknown) => value,
          },
          {
            type: "slider",
            id: "selected-texture:vector-alpha",
            label: "Vector alpha",
            value: settings?.vectorAlphaPercent ?? 100,
            min: 0,
            max: 100,
            step: 1,
            unit: "%",
            disabled:
              !enabled ||
              passControlsDisabled ||
              !effectiveSettings?.vectorsVisible,
            commandId: "visualization.target.set-vector-alpha-percent",
            commandInput: (value: unknown) => value,
          },
          {
            type: "slider",
            id: "selected-texture:vector-thickness",
            label: "Vector thickness",
            value: settings?.vectorThickness ?? 1,
            min: 0.1,
            max: 8,
            step: 0.1,
            disabled:
              !enabled ||
              passControlsDisabled ||
              !effectiveSettings?.vectorsVisible,
            commandId: "visualization.target.set-vector-thickness",
            commandInput: (value: unknown) => value,
          },
        ],
      },
      {
        id: "view-selected-render",
        icon: icon(BoxSelect),
        label: "Render",
        iconColor: "text-amber-300",
        disabled: !enabled,
        menu: [
          {
            type: "label",
            id: "selected:header",
            label: "Selected object",
            badge: targetBadge,
          },
          {
            type: "status",
            id: "selected:state",
            label: "Target",
            value: `${targetLabel} r${revision}`,
            tone: enabled ? "success" : "warning",
          },
          {
            type: "checkbox",
            id: "selected:visible",
            label: "Target visible",
            checked: settings?.visible ?? false,
            disabled: !enabled,
            commandId: "visualization.target.set-visible",
            commandInput: (checked: boolean) => checked,
          },
          {
            type: "radio-group",
            id: "selected:render-mode",
            label: "Render mode",
            value: selectedRenderMode,
            disabled: !enabled || passControlsDisabled,
            items: isAirboxLikeTarget
              ? [
                  { value: "wireframe", label: "Wireframe" },
                  { value: "off", label: "Off" },
                ]
              : SELECTED_RENDER_ITEMS.map((item) => ({ ...item })),
            commandId: "visualization.target.set-render-mode",
            commandInput: (value: unknown) => value,
          },
          {
            type: "radio-group",
            id: "selected:geometry-scope",
            label: "Geometry scope",
            value: settings?.geometryScope ?? "full",
            disabled: !enabled || passControlsDisabled,
            items: GEOMETRY_SCOPE_ITEMS.map((item) => ({
              ...item,
            })),
            commandId: "visualization.target.set-geometry-scope",
            commandInput: (value: unknown) => value,
          },
            ...(isAirboxLikeTarget ? [] : [{
            type: "checkbox",
            id: "selected:wireframe",
            label: "Wireframe on/off",
            checked: effectiveSettings?.wireframeVisible ?? false,
            disabled: !enabled || passControlsDisabled,
            commandId: "visualization.target.set-wireframe-visible",
            commandInput: (checked: boolean) => checked,
          } as RibbonMenuNode]),
          {
            type: "color",
            id: "selected:wireframe-color",
            label: "Wireframe color",
            value: settings?.wireframeColor ?? targetDefaults.wireframeColor,
            disabled:
              !enabled ||
              passControlsDisabled ||
              !effectiveSettings?.wireframeVisible,
            commandId: "visualization.target.set-wireframe-color",
            commandInput: (value: unknown) => value,
          },
          {
            type: "slider",
            id: "selected:wireframe-opacity",
            label: "Wireframe opacity",
            value: settings?.wireframeOpacityPercent ?? 100,
            min: 0,
            max: 100,
            step: 1,
            unit: "%",
            disabled:
              !enabled ||
              passControlsDisabled ||
              !effectiveSettings?.wireframeVisible,
            commandId: "visualization.target.set-wireframe-opacity-percent",
            commandInput: (value: unknown) => value,
          },
          ...(isAirboxLikeTarget ? [] : [{
            type: "checkbox",
            id: "selected:frame",
            label: "Frame on/off",
            checked: effectiveSettings?.boundsVisible ?? false,
            disabled: !enabled || passControlsDisabled,
            commandId: "visualization.target.set-bounds-visible",
            commandInput: (checked: boolean) => checked,
          } as RibbonMenuNode]),
          ...(isAirboxLikeTarget ? [] : [{
            type: "checkbox",
            id: "selected:points",
            label: "Points on/off",
            checked: effectiveSettings?.pointsVisible ?? false,
            disabled: !enabled || passControlsDisabled,
            commandId: "visualization.target.set-points-visible",
            commandInput: (checked: boolean) => checked,
          } as RibbonMenuNode]),
          ...(targetCapabilities?.supportsPoints === false
            ? []
            : [{
                type: "color",
                id: "selected:point-color",
                label: "Point color",
                value: settings?.pointColor ?? targetDefaults.pointColor,
                disabled:
                  !enabled ||
                  passControlsDisabled ||
                  !effectiveSettings?.pointsVisible,
                commandId: "visualization.target.set-point-color",
                commandInput: (value: unknown) => value,
              } as RibbonMenuNode]),
          {
            type: "item",
            id: "selected:clear",
            label: "Clear per-object overrides",
            disabled: !enabled,
            commandId: "visualization.target.clear-overrides",
          },
        ],
      },
      buildClipAction(context),
      {
        id: "view-selected-opacity",
        icon: icon(Blend),
        label: "Opacity",
        iconColor: "text-lime-300",
        disabled: !enabled || passControlsDisabled,
        menu: [
          {
            type: "slider",
            id: "selected-opacity:slider",
            label: "Opacity",
            value: settings?.surfaceOpacityPercent ?? 100,
            min: 0,
            max: 100,
            step: 1,
            unit: "%",
            disabled: !enabled || passControlsDisabled,
            commandId: "visualization.target.set-opacity-percent",
            commandInput: (value: unknown) => value,
          },
          {
            type: "item",
            id: "selected-opacity:100",
            label: "100%",
            disabled: !enabled || passControlsDisabled,
            commandId: "visualization.target.set-opacity-percent",
            commandInput: 100,
          },
          {
            type: "item",
            id: "selected-opacity:70",
            label: "70%",
            disabled: !enabled || passControlsDisabled,
            commandId: "visualization.target.set-opacity-percent",
            commandInput: 70,
          },
          {
            type: "item",
            id: "selected-opacity:35",
            label: "35%",
            disabled: !enabled || passControlsDisabled,
            commandId: "visualization.target.set-opacity-percent",
            commandInput: 35,
          },
          {
            type: "item",
            id: "selected-opacity:15",
            label: "Ghost 15%",
            disabled: !enabled || passControlsDisabled,
            commandId: "visualization.target.set-opacity-percent",
            commandInput: 15,
          },
        ],
      },
    ],
  };
}

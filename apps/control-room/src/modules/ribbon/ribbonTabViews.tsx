import {
  FileText,
  Save,
  Upload,
  Sparkles,
  Box,
  Camera,
  Monitor,
  PanelRight,
  Scissors,
  Eye,
  Sigma,
  Zap,
  Layers3,
  Target,
  Ruler,
  MousePointer2,
  Move3D,
  Download,
  Triangle,
  BoxSelect,
  Activity,
  Blend,
  Maximize2,
  ChartSpline,
  CircleDashed,
  Crop,
  Crosshair,
  FileDown,
  Grip,
  Hand,
  LayoutGrid,
  Maximize,
  MoveUpRight,
  Palette,
  ScanSearch,
  Waves,
  ZoomIn,
  ZoomOut,
} from "lucide-react";

import type { RibbonTabContent } from "./ribbonTypes";
import {
  icon,
  C,
  menu,
} from "./ribbonCommon";

import {
  fieldCatalogQuantitySupportsAirbox,
  fieldCatalogQuantitySupportsSpatialVisualization,
  quantityCatalogEntrySupportsAirbox,
  quantityCatalogEntrySupportsSpatialVisualization,
  quantityCatalogPickerItem,
} from "@/kernel/api/quantityIds";
import { RIBBON_CROSS_SECTION_BEGIN_DRAFT_COMMAND } from "./ribbonCommands";
import { VIEWPORT_3D_QUALITY_PROFILE_LABELS } from "@/shared/viewport3dQualityLabels";

import type {
  FieldCatalogResource,
  QuantityCatalogResource,
  VisualizationStatePatch,
} from "@/kernel/api/apiTypes";

import type {
  SurfaceColorSource,
  VisualizationColorMode,
  VisualizationGeometryScope,
  VisualizationRenderMode,
  VisualizationTargetKind,
} from "@/kernel/visualization/ObjectVisualizationController";
import { SCALAR_COLOR_PALETTE_ITEMS } from "@/shared/visualization/scalarColorPalette";

export type FieldComponentPatch = NonNullable<VisualizationStatePatch["field_component"]>;
export type VectorColorModePatch = NonNullable<
  NonNullable<VisualizationStatePatch["vector_style"]>["color_mode"]
>;
export type VectorLayerDomainPatch = NonNullable<
  NonNullable<
    NonNullable<VisualizationStatePatch["layers"]>["vectors"]
  >["domain"]
>;

export function quantityItemsForVisualizationTarget(
  activeQuantityId: string,
  targetKind?: VisualizationTargetKind,
  fieldCatalog?: FieldCatalogResource | null,
  quantityCatalog?: QuantityCatalogResource | null,
): Array<{ disabled?: boolean; label: string; value: string }> {
  if (!fieldCatalog && !quantityCatalog) {
    return [
      {
        disabled: true,
        label: `Loading quantity catalog / ${activeQuantityId}`,
        value: activeQuantityId,
      },
    ];
  }
  const isSupported = targetKind === "airbox"
    ? quantityCatalogEntrySupportsAirbox
    : quantityCatalogEntrySupportsSpatialVisualization;
  const capabilityItems = quantityCatalog?.quantities.flatMap((quantity) =>
    isSupported(quantity) ? [quantityCatalogPickerItem(
      quantity,
      quantity.unit ? `${quantity.label} / ${quantity.unit}` : quantity.label || quantity.id,
    )] : [],
  ) ?? [];
  const fieldItems = fieldCatalog ? fieldCatalog.quantities.flatMap((quantity) => {
    if (!fieldCatalogQuantitySupportsSpatialVisualization(quantity) || (
      targetKind === "airbox" && !fieldCatalogQuantitySupportsAirbox(fieldCatalog, quantity.quantity_id)
    )) return [];
    const label = quantity.label || quantity.quantity_id;
    return [{
      value: quantity.quantity_id,
      label: quantity.unit ? `${label} / ${quantity.unit}` : label,
    }];
  }) : [];
  const baseItems = quantityCatalog
    ? mergeQuantityItems(capabilityItems, fieldItems)
    : fieldItems;
  if (targetKind === "airbox") {
    return baseItems;
  }
  return baseItems.some((item) => item.value === activeQuantityId)
    ? baseItems
    : [
        {
          disabled: Boolean(fieldCatalog || quantityCatalog),
          value: activeQuantityId,
          label: fieldCatalog || quantityCatalog
            ? `Unavailable / ${activeQuantityId}`
            : activeQuantityId,
        },
        ...baseItems,
      ];
}

function mergeQuantityItems(
  capabilityItems: Array<{ disabled?: boolean; label: string; value: string }>,
  fieldItems: Array<{ label: string; value: string }>,
): Array<{ disabled?: boolean; label: string; value: string }> {
  const merged = new Map<string, { disabled?: boolean; label: string; value: string }>();
  for (const item of capabilityItems) merged.set(item.value, item);
  for (const item of fieldItems) {
    if (!merged.has(item.value)) merged.set(item.value, item);
  }
  return Array.from(merged.values());
}

export const VECTOR_COLOR_ITEMS: Array<{
  label: string;
  value: VisualizationColorMode;
}> = [
  { value: "orientation", label: "HSL orientation" },
  { value: "magnitude",   label: "Magnitude" },
  { value: "x",           label: "X component" },
  { value: "y",           label: "Y component" },
  { value: "z",           label: "Z component" },
  { value: "monochrome",  label: "Monochrome" },
];

export const SURFACE_COLOR_SOURCE_ITEMS: Array<{
  label: string;
  value: SurfaceColorSource;
}> = [
  { value: "solid", label: "Solid" },
  { value: "orientation", label: "HSL orientation" },
  { value: "component_x", label: "Component X" },
  { value: "component_y", label: "Component Y" },
  { value: "component_z", label: "Component Z" },
  { value: "magnitude", label: "Magnitude |m|" },
  { value: "colormap", label: "Colormap" },
];

export const SELECTED_SURFACE_COLOR_SOURCE_ITEMS = [
  { value: "inherit", label: "Inherited" },
  ...SURFACE_COLOR_SOURCE_ITEMS,
];

export const VECTOR_COMPONENT_ITEMS = [
  { value: "3D",       label: "3D vectors" },
  { value: "magnitude",label: "Magnitude |v|" },
  { value: "x",        label: "X" },
  { value: "y",        label: "Y" },
  { value: "z",        label: "Z" },
];

export const MESH_RENDER_ITEMS = [
  { value: "surface",        label: "Shaded surface" },
  { value: "surface+edges",  label: "Shaded + wireframe" },
  { value: "wireframe",      label: "Wireframe" },
  { value: "points",         label: "Points (nodes)" },
];

export const SELECTED_RENDER_ITEMS: Array<{
  label: string;
  value: VisualizationRenderMode;
}> = [
  { value: "surface",       label: "Shaded" },
  { value: "surface+edges", label: "Shaded + wireframe" },
  { value: "wireframe",     label: "Wireframe" },
  { value: "points",        label: "Points" },
];

export const AIRBOX_EXTENT_ITEMS = [
  { value: "surface", label: "Surface" },
  { value: "full",    label: "Full" },
];

export const GEOMETRY_SCOPE_ITEMS: Array<{
  label: string;
  value: VisualizationGeometryScope;
}> = [
  { value: "surface", label: "Surface only" },
  { value: "full", label: "Full volume" },
];

export const homeTab: RibbonTabContent = {
  tabId: "home",
  groups: [
    {
      id: "project",
      title: "Project",
      subtitle: "files",
      tone: "neutral",
      actions: [
        { id: "open",       icon: icon(FileText),            label: "Open",      shortcut: "Ctrl+O", preview: true, disabled: true, iconColor: C.blue, menu: menu("home-open", "Project", [["New problem", "Ctrl+N"], ["Open project", "Ctrl+O"], "Open example", "Recent sessions"]) },
        { id: "study.save-field-state", icon: icon(Save), label: "Save Field", iconColor: C.blue },
        { id: "study.load-field-state", icon: icon(Upload), label: "Load Field", iconColor: C.lavender },
        { id: "vis-preset", icon: icon(Sparkles),            label: "3D Visual", preview: true, disabled: true, iconColor: C.lavender, menu: menu("home-visual", "Visual preset", ["Publication figure", "Live control room", "Debug overlays"]) },
      ],
    },
    {
      id: "workspace",
      title: "Workspace",
      subtitle: "layout",
      tone: "neutral",
      actions: [
        {
          id: "home-camera-rotation",
          icon: icon(Camera),
          label: "Rotation mode",
          iconColor: "text-sky-300",
          menu: [
            {
              type: "radio-group",
              id: "home-camera:rotation-mode",
              label: "Rotation mode",
              value: "camera",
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
        },
        {
          id: "ws-panel",
          icon: icon(PanelRight),
          label: "Panel",
          menu: [
            { type: "label", id: "home-panels:label", label: "Panels" },
            {
              type: "checkbox",
              id: "home-panels:explorer",
              label: "Explorer",
              checked: true,
              commandId: "panels:explorer:toggle",
            },
            {
              type: "checkbox",
              id: "home-panels:inspector",
              label: "Inspector",
              checked: true,
              commandId: "panels:inspector:toggle",
            },
            {
              type: "checkbox",
              id: "home-panels:bottom-dock",
              label: "Bottom dock",
              checked: true,
              commandId: "panels:footer:toggle",
            },
            { type: "separator", id: "home-panels:separator" },
            {
              type: "item",
              id: "home-panels:reset-layout",
              label: "Reset layout",
              preview: true,
              disabled: true,
            },
          ],
        },
        { id: "ws-focus",   icon: icon(Eye),       label: "Focus", preview: true, disabled: true, iconColor: C.teal },
      ],
    },
  ],
};

const PLANAR_TOOLBAR_RIBBON_ACTIONS: RibbonTabContent["groups"][number]["actions"] = ([
  ["field-map.tool.navigate", Hand, "Navigate"],
  ["field-map.tool.zoom-box", ScanSearch, "Zoom box"],
  ["field-map.tool.crop", Crop, "Crop"],
  ["field-map.tool.inspect", Crosshair, "Inspect"],
  ["field-map.tool.profile", ChartSpline, "Profile"],
  ["field-map.tool.measure", Ruler, "Measure"],
  ["field-map.zoom-in", ZoomIn, "Zoom in"],
  ["field-map.zoom-out", ZoomOut, "Zoom out"],
  ["field-map.fit", Maximize, "Fit"],
  ["field-map.toggle-vectors", MoveUpRight, "Vectors"],
  ["field-map.toggle-points", Grip, "Points"],
  ["field-map.toggle-mesh", Triangle, "Mesh"],
  ["field-map.toggle-streamlines", Waves, "Field lines"],
  ["field-map.toggle-contours", CircleDashed, "Contours"],
  ["field-map.toggle-multislice", LayoutGrid, "Slices"],
  ["field-map.toggle-legend", Palette, "Legend"],
] as const).map(([id, Icon, label]) => ({ id, icon: icon(Icon), label, size: "compact" as const }));

export const viewTab: RibbonTabContent = {
  tabId: "view",
  groups: [
    // ── Group 1: Global Display (3D render defaults) ───────────────────────
    {
      id: "view-global-display",
      title: "Global Display",
      subtitle: "3D render defaults",
      tone: "neutral",
      actions: [
        {
          id: "view-3d-status",
          icon: icon(Activity),
          label: "3D Active",
          iconColor: "text-emerald-300",
          menu: [
            { type: "label",  id: "3d-status:header", label: "3D visualization", badge: "active" },
            { type: "status", id: "3d-status:reason",  label: "Status",          value: "3D visualization is rendering",  tone: "success" },
            { type: "status", id: "3d-status:detail",  label: "Detail",          value: "WebGL renderer active" },
          ],
        },
        {
          id: "view-render-quality",
          icon: icon(Monitor),
          label: "Quality",
          iconColor: "text-green-300",
          menu: [
            {
              type: "radio-group",
              id: "3d-quality:profile",
              label: "3D quality profile",
              value: "interactive",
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
        },
        {
          id: "view-surface",
          icon: icon(Box),
          label: "Surface",
          iconColor: "text-teal-300",
          menu: [
            { type: "label",    id: "surface:header",           label: "Surface display",        badge: "on" },
            { type: "status",   id: "surface:scope",            label: "Scope",                  value: "Global ferromagnet surface" },
            { type: "checkbox", id: "surface:visible",          label: "Surface on/off",         checked: true },
            { type: "separator",id: "surface:s0" },
            { type: "radio-group", id: "surface:mesh-display",  label: "Render mode",            value: "surface",    items: MESH_RENDER_ITEMS },
            { type: "checkbox", id: "surface:wireframe",        label: "Wireframe on/off",       checked: true },
            { type: "checkbox", id: "surface:frame",            label: "Frame on/off",           checked: false },
            { type: "checkbox", id: "surface:points",           label: "Points on/off",          checked: false },
            { type: "slider",   id: "surface:opacity",          label: "Opacity",                value: 55, min: 0, max: 100, step: 1, unit: "%" },
          ],
        },
        {
          id: "view-texture",
          icon: icon(Sparkles),
          label: "Texture",
          iconColor: "text-purple-300",
          menu: [
            { type: "label",    id: "texture:header",        label: "Surface coloring", badge: "HSL" },
            { type: "radio-group", id: "texture:source",     label: "Color source",      value: "orientation", items: SURFACE_COLOR_SOURCE_ITEMS },
            { type: "separator",id: "texture:s0" },
            { type: "status",   id: "texture:field-status",  label: "Field status",      value: "unknown" },
          ],
        },
        {
          id: "view-quantity",
          icon: icon(Sigma),
          label: "Quantity",
          iconColor: "text-sky-300",
          menu: [
            { type: "label",    id: "quantity:header",          label: "Active quantity" },
            { type: "status",   id: "quantity:current",         label: "Current", value: "m — Magnetization" },
            { type: "checkbox", id: "quantity:overlay-visible", label: "Quantity overlay on/off", checked: true },
            { type: "separator",id: "quantity:s0" },
            { type: "radio-group", id: "quantity:source",       label: "Quantity source", value: "m", items: quantityItemsForVisualizationTarget("m") },
            { type: "separator",id: "quantity:s1" },
            {
              type: "submenu",
              id: "quantity:colormap",
              label: "Colormap",
              nodes: [
                {
                  type: "radio-group",
                  id: "quantity:shader",
                  label: "Colormap",
                  value: "viridis",
                  items: SCALAR_COLOR_PALETTE_ITEMS,
                },
                { type: "checkbox",    id: "quantity:auto-scale",         label: "Auto-scale range",       checked: true },
                { type: "separator",   id: "quantity:colormap:s0" },
                { type: "radio-group", id: "quantity:vector-coloring",    label: "Vector coloring",        value: "orientation", items: VECTOR_COLOR_ITEMS },
                { type: "color",       id: "quantity:vector-mono-color",  label: "Monochrome vector color", value: "var(--fm-accent)", disabled: true },
              ],
            },
          ],
        },
        {
          id: "view-vectors",
          icon: icon(Zap),
          label: "Vectors",
          iconColor: "text-cyan-300",
          menu: [
            { type: "label",    id: "vectors:header",   label: "Field arrows",                badge: "off" },
            { type: "checkbox", id: "vectors:visible",  label: "Show vectors / field arrows", checked: false },
            { type: "slider",   id: "vectors:density",  label: "Vector glyph budget",         value: 1200, min: 8, max: 4096, step: 8 },
            {
              type: "submenu",
              id: "vectors:placement",
              label: "Arrow placement",
              nodes: [
                { type: "checkbox", id: "vectors:centered-anchor", label: "Center arrows on mesh nodes", checked: true },
                { type: "checkbox", id: "vectors:surface-offset",  label: "Lift surface arrows",         checked: false },
              ],
            },
            { type: "radio-group", id: "vectors:component", label: "Vector component", value: "3D", items: VECTOR_COMPONENT_ITEMS },
            {
              type: "submenu",
              id: "vectors:size",
              label: "Arrow size",
              nodes: [
                { type: "slider", id: "vectors:length",    label: "Length scale", value: 1,   min: 0.2, max: 4,   step: 0.1 },
                { type: "slider", id: "vectors:thickness", label: "Thickness",    value: 1,   min: 0.2, max: 4,   step: 0.1 },
                { type: "slider", id: "vectors:alpha",     label: "Alpha",        value: 0.9, min: 0,   max: 1,   step: 0.05 },
              ],
            },
            {
              type: "radio-group",
              id: "vectors:domain",
              label: "Vector domain",
              value: "auto",
              items: [
                { value: "auto",          label: "Auto" },
                { value: "magnetic_only", label: "Magnetic objects only" },
                { value: "full_domain",   label: "Full domain" },
                { value: "airbox_only",   label: "Airbox only" },
              ],
            },
            { type: "radio-group", id: "vectors:colors",     label: "Vector colors",           value: "orientation", items: VECTOR_COLOR_ITEMS },
            { type: "color",       id: "vectors:mono-color",  label: "Monochrome vector color", value: "var(--fm-accent)", disabled: true },
          ],
        },
        {
          id: "view-airbox",
          icon: icon(Box),
          label: "Airbox",
          iconColor: "text-blue-300",
          menu: [
            { type: "label",    id: "airbox:header",  label: "Airbox display", badge: "hidden" },
            { type: "checkbox", id: "airbox:visible", label: "Airbox on/off",  checked: false },
            { type: "separator",id: "airbox:s-primitive" },
            { type: "label",    id: "airbox:primitive-section", label: "Surface", badge: "off" },
            { type: "checkbox", id: "airbox:shaded",            label: "Shaded on/off",    checked: false },
            { type: "checkbox", id: "airbox:wireframe",         label: "Wireframe on/off", checked: true },
            { type: "radio-group", id: "airbox:wireframe-scope",label: "Wireframe extent", value: "full", items: AIRBOX_EXTENT_ITEMS },
            { type: "separator",id: "airbox:s-points" },
            { type: "label",    id: "airbox:points-section",    label: "Points", badge: "off" },
            { type: "checkbox", id: "airbox:points",            label: "Points on/off",  checked: false },
            { type: "radio-group", id: "airbox:points-scope",   label: "Points extent",  value: "surface", items: AIRBOX_EXTENT_ITEMS },
            { type: "separator",id: "airbox:s-vectors" },
            { type: "label",    id: "airbox:vectors-section",   label: "Vectors", badge: "off" },
            { type: "checkbox", id: "airbox:vectors",           label: "Vectors on/off", checked: false },
            { type: "radio-group", id: "airbox:vectors-scope",  label: "Vectors extent", value: "full", items: AIRBOX_EXTENT_ITEMS },
            {
              type: "submenu",
              id: "airbox:vectors-submenu",
              label: "Airbox vectors",
              nodes: [
                { type: "slider", id: "airbox:vectors-density",   label: "Density / Every N", value: 4, min: 1, max: 64,  step: 1 },
                { type: "slider", id: "airbox:vectors-length",    label: "Length scale",       value: 1, min: 0.2, max: 4, step: 0.1 },
                { type: "slider", id: "airbox:vectors-thickness", label: "Thickness",          value: 1, min: 0.2, max: 4, step: 0.1 },
                { type: "slider", id: "airbox:vectors-alpha",     label: "Alpha",              value: 0.9, min: 0, max: 1, step: 0.05 },
              ],
            },
            {
              type: "submenu",
              id: "airbox:vector-colors",
              label: "Airbox vector colors",
              nodes: [
                { type: "radio-group", id: "airbox:vector-coloring",  label: "Vector colors",           value: "orientation", items: VECTOR_COLOR_ITEMS },
                { type: "color",       id: "airbox:vector-mono-color", label: "Monochrome vector color", value: "var(--fm-accent)", disabled: true },
              ],
            },
            { type: "separator",id: "airbox:s-visible" },
            { type: "slider",   id: "airbox:opacity",            label: "Opacity", value: 35, min: 0, max: 100, step: 1, unit: "%" },
            { type: "separator",id: "airbox:s0" },
            { type: "item",     id: "airbox:focus",  label: "Focus airbox",         disabled: true },
            { type: "item",     id: "airbox:reset",  label: "Reset airbox display" },
          ],
        },
        {
          id: "view-render-layers",
          icon: icon(Layers3),
          label: "Mesh View",
          iconColor: "text-emerald-300",
          menu: [
            { type: "radio-group", id: "layers:mesh-mode", label: "Mesh render mode", value: "surface", items: MESH_RENDER_ITEMS },
            { type: "slider",      id: "layers:opacity",   label: "Mesh opacity",     value: 100, min: 0, max: 100, step: 1, unit: "%" },
            {
              type: "submenu",
              id: "layers:trim",
              label: "3D trim",
              nodes: [
                { type: "checkbox",  id: "trim:enabled",      label: "TRIM enabled",         checked: false, commandId: "viewport-3d.trim-toggle" },
                { type: "checkbox",  id: "trim:camera-peel",  label: "Dynamic camera peel",  checked: false, commandId: "viewport-3d.dynamic-camera-peel-toggle" },
                { type: "item",      id: "trim:open-in-2d",   label: "Inspect slice in 2D View", disabled: true, commandId: "viewport-3d.trim-open-in-2d" },
                { type: "separator", id: "trim:s-presets" },
                { type: "item",      id: "trim:preset-half-x", label: "Half X",         commandId: "viewport-3d.trim-preset-half-x" },
                { type: "item",      id: "trim:preset-half-y", label: "Half Y",         commandId: "viewport-3d.trim-preset-half-y" },
                { type: "item",      id: "trim:preset-half-z", label: "Half Z",         commandId: "viewport-3d.trim-preset-half-z" },
                { type: "item",      id: "trim:preset-octant", label: "Octant cutaway", commandId: "viewport-3d.trim-preset-octant" },
                { type: "separator", id: "trim:s0" },
                { type: "label",    id: "trim:x:label",   label: "X axis", badge: "off" },
                { type: "checkbox", id: "trim:x:enabled", label: "X trim", checked: false, commandId: "viewport-3d.trim-toggle-axis" },
                { type: "slider",   id: "trim:x:min",     label: "X min",  value: 0,   min: 0, max: 100, step: 1, unit: "%", commandId: "viewport-3d.trim-set-box-bound" },
                { type: "slider",   id: "trim:x:max",     label: "X max",  value: 100, min: 0, max: 100, step: 1, unit: "%", commandId: "viewport-3d.trim-set-box-bound" },
                { type: "item",     id: "trim:x:reset",   label: "Reset X", commandId: "viewport-3d.trim-reset-axis" },
                { type: "separator",id: "trim:x:sep" },
                { type: "label",    id: "trim:y:label",   label: "Y axis", badge: "off" },
                { type: "checkbox", id: "trim:y:enabled", label: "Y trim", checked: false, commandId: "viewport-3d.trim-toggle-axis" },
                { type: "slider",   id: "trim:y:min",     label: "Y min",  value: 0,   min: 0, max: 100, step: 1, unit: "%", commandId: "viewport-3d.trim-set-box-bound" },
                { type: "slider",   id: "trim:y:max",     label: "Y max",  value: 100, min: 0, max: 100, step: 1, unit: "%", commandId: "viewport-3d.trim-set-box-bound" },
                { type: "item",     id: "trim:y:reset",   label: "Reset Y", commandId: "viewport-3d.trim-reset-axis" },
                { type: "separator",id: "trim:y:sep" },
                { type: "label",    id: "trim:z:label",   label: "Z axis", badge: "off" },
                { type: "checkbox", id: "trim:z:enabled", label: "Z trim", checked: false, commandId: "viewport-3d.trim-toggle-axis" },
                { type: "slider",   id: "trim:z:min",     label: "Z min",  value: 0,   min: 0, max: 100, step: 1, unit: "%", commandId: "viewport-3d.trim-set-box-bound" },
                { type: "slider",   id: "trim:z:max",     label: "Z max",  value: 100, min: 0, max: 100, step: 1, unit: "%", commandId: "viewport-3d.trim-set-box-bound" },
                { type: "item",     id: "trim:z:reset",   label: "Reset Z", commandId: "viewport-3d.trim-reset-axis" },
                { type: "separator",id: "trim:s1" },
                { type: "item",     id: "trim:reset-all", label: "Reset all", commandId: "viewport-3d.trim-reset" },
              ],
            },
          ],
        },
      ],
    },

    // ── Group 2: Orientation widgets ───────────────────────────────────────
    {
      id: "view-orientation-tools",
      title: "Orientation",
      subtitle: "3D box and HSL",
      tone: "neutral",
      actions: [
        {
          id: "viewport-3d.toggle-viewcube",
          icon: icon(Box),
          label: "3D Box",
          iconColor: "text-sky-300",
        },
        {
          id: "view-hsl-reference",
          icon: icon(Target),
          label: "HSL Sphere",
          iconColor: "text-fuchsia-300",
          menu: [
            {
              type: "radio-group",
              id: "orientation:hsl-reference",
              label: "Visibility",
              value: "auto",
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
        },
      ],
    },

    // ── Group 3: Planar field map ───────────────────────────────────────────
    {
      id: "view-slice-2d",
      title: "2D View",
      subtitle: "planar monitor",
      tone: "neutral",
      actions: [
        {
          id: RIBBON_CROSS_SECTION_BEGIN_DRAFT_COMMAND,
          icon: icon(Scissors),
          label: "Monitor",
          iconColor: "text-orange-300",
          tooltip: "Create a planar monitor draft",
        },
        {
          id: "field-map.open",
          icon: icon(Triangle),
          label: "Open",
          iconColor: "text-sky-300",
          tooltip: "Open the active monitor in 2D View",
        },
        // Same command ids as the 2D view toolbar (spec 12 §5.1): tools,
        // navigation and whole-view masks.
        ...PLANAR_TOOLBAR_RIBBON_ACTIONS,
        {
          id: "field-map.export-png",
          icon: icon(Download),
          label: "Export",
          iconColor: "text-amber-300",
          tooltip: "Export the current 2D field map",
        },
        {
          id: "field-map.export-data",
          icon: icon(FileDown),
          label: "Data",
          size: "compact",
          tooltip: "Export the current 2D field data",
        },
      ],
    },

    // ── Group 4: Selected Display (per-object overrides) ───────────────────
    {
      id: "view-selected-display",
      title: "Selected Display",
      subtitle: "Per object",
      tone: "selection",
      actions: [
        {
          id: "view-selected-texture",
          icon: icon(Sparkles),
          label: "Coloring",
          iconColor: "text-teal-300",
          disabled: true,
          menu: [
            { type: "label",    id: "selected-texture:header", label: "Selected coloring", badge: "inherit" },
            { type: "status",   id: "selected-texture:state",  label: "Global coloring",   value: "Enabled" },
            { type: "checkbox", id: "selected-texture:visible",label: "Surface on/off",   checked: true, disabled: true },
          ],
        },
        {
          id: "view-selected-render",
          icon: icon(BoxSelect),
          label: "Render",
          iconColor: "text-amber-300",
          disabled: true,
          menu: [
            { type: "label",    id: "selected:header",      label: "Selected object", badge: "none" },
            { type: "status",   id: "selected:state",       label: "State",           value: "No selection" },
            {
              type: "radio-group",
              id: "selected:render-mode",
              label: "Render mode",
              value: "inherit",
              disabled: true,
              items: SELECTED_RENDER_ITEMS,
            },
            { type: "item", id: "selected:clear", label: "Clear per-object overrides", disabled: true },
          ],
        },
        {
          id: "view-selected-clip",
          icon: icon(Scissors),
          label: "Clip",
          iconColor: "text-orange-300",
          disabled: true,
          menu: [
            { type: "label",  id: "selected-clip:header",  label: "Selected clip", badge: "planned" },
            { type: "status", id: "selected-clip:runtime", label: "Runtime",       value: "Runtime supports one active clip axis", tone: "warning" },
          ],
        },
        {
          id: "view-selected-opacity",
          icon: icon(Blend),
          label: "Opacity",
          iconColor: "text-lime-300",
          disabled: true,
          menu: [
            { type: "slider", id: "selected-opacity:slider", label: "Opacity", value: 100, min: 0, max: 100, step: 1, unit: "%", disabled: true },
            { type: "item", id: "selected-opacity:100", label: "100%" },
            { type: "item", id: "selected-opacity:70",  label: "70%" },
            { type: "item", id: "selected-opacity:35",  label: "35%" },
            { type: "item", id: "selected-opacity:15",  label: "Ghost 15%" },
          ],
        },
      ],
    },

    // ── Group 5: Manipulate (camera/gizmo/transform) ───────────────────────
    {
      id: "view-manipulate",
      title: "Manipulate",
      subtitle: "Camera and gizmo",
      tone: "authoring",
      actions: [
        {
          id: "view-control-mode",
          icon: icon(MousePointer2),
          label: "Control",
          iconColor: "text-violet-300",
          menu: [
            {
              type: "radio-group",
              id: "control:mode",
              label: "Control mode",
              value: "camera",
              items: [
                { value: "camera",     label: "Camera navigation" },
                { value: "select",     label: "Select object",    disabled: true },
                { value: "manipulate", label: "Manipulate selected", disabled: true },
              ],
            },
          ],
        },
        {
          id: "viewport-3d.inspect-toggle",
          icon: icon(Target),
          label: "Inspect",
          iconColor: "text-emerald-300",
          tooltip: "Inspect displayed field values under the cursor",
        },
        {
          id: "view-transform-gizmo",
          icon: icon(Move3D),
          label: "Gizmo",
          iconColor: "text-fuchsia-300",
          menu: [
            {
              type: "radio-group",
              id: "gizmo:scope",
              label: "Scope",
              value: "camera",
              items: [
                { value: "object",  label: "Object transform",  disabled: true },
                { value: "texture", label: "Texture transform", disabled: true },
                { value: "camera",  label: "Camera only / no gizmo" },
              ],
            },
            {
              type: "radio-group",
              id: "gizmo:tool",
              label: "Tool",
              value: "move",
              items: [
                { value: "move",   label: "Move / Translate" },
                { value: "rotate", label: "Rotate" },
                { value: "scale",  label: "Scale" },
              ],
            },
            { type: "separator", id: "gizmo:s0" },
            { type: "item", id: "gizmo:focus", label: "Focus selected", disabled: true },
          ],
        },
      ],
    },

    // ── Group 6: Snapshot / Export ─────────────────────────────────────────
    {
      id: "view-snapshot-export",
      title: "Snapshot / Export",
      subtitle: "Output",
      tone: "sync",
      actions: [
        {
          id: "view-snapshot",
          icon: icon(Camera),
          label: "Snapshot",
          iconColor: "text-rose-300",
          menu: [
            { type: "item", id: "snapshot:current",     label: "Capture current viewport" },
            { type: "item", id: "snapshot:transparent", label: "Capture transparent background", disabled: true },
            { type: "item", id: "snapshot:overlays",    label: "Capture with overlays" },
            { type: "item", id: "snapshot:no-overlays", label: "Capture without overlays", disabled: true },
          ],
        },
        {
          id: "view-export",
          icon: icon(Download),
          label: "Export",
          iconColor: "text-teal-300",
          menu: [
            { type: "item", id: "export:image",  label: "Export viewport image" },
            { type: "item", id: "export:state",  label: "Export viewport state" },
            { type: "item", id: "export:preset", label: "Save as visualization preset" },
          ],
        },
      ],
    },

    // ── Group 7: Display (mode, camera, panels, axes) ──────────────────────
    {
      id: "view-display",
      title: "Display",
      subtitle: "Mode, camera, panels",
      tone: "neutral",
      actions: [
        {
          id: "view-mode-menu",
          icon: icon(Monitor),
          label: "Mode",
          iconColor: "text-indigo-300",
          menu: [
            {
              type: "radio-group",
              id: "view-mode:radio",
              label: "Viewport mode",
              value: "3D",
              items: [
                { value: "3D",      label: "3D" },
                { value: "2D",      label: "2D" },
                { value: "Mesh",    label: "Mesh" },
                { value: "Analyze", label: "Analyze / Results" },
              ],
            },
            { type: "item", id: "view-mode:preset", label: "Create 3D visualization preset" },
          ],
        },
        {
          id: "view-camera",
          icon: icon(Camera),
          label: "Camera settings",
          iconColor: "text-sky-300",
          menu: [
            { type: "item", id: "camera:parameters", label: "Camera parameters", commandId: "viewport-3d.open-camera-dialog" },
            { type: "item", id: "camera:focus",     label: "Focus selected",  disabled: true },
            { type: "item", id: "camera:frame-all", label: "Frame all",       disabled: true },
            { type: "item", id: "camera:trackball", label: "Trackball navigation", disabled: true },
            { type: "item", id: "camera:orbit",     label: "Orbit navigation",     disabled: true },
          ],
        },
        {
          id: "view-projection",
          icon: icon(Maximize2),
          label: "Ortho",
          iconColor: "text-violet-300",
          tooltip: "Toggle perspective / orthographic projection",
        },
        {
          id: "view-object-context",
          icon: icon(Layers3),
          label: "Context",
          iconColor: "text-cyan-300",
          disabled: true,
        },
        {
          id: "view-object-isolate",
          icon: icon(BoxSelect),
          label: "Isolate",
          iconColor: "text-amber-300",
          disabled: true,
        },
        {
          id: "view-panels",
          icon: icon(PanelRight),
          label: "Panels",
          menu: [
            { type: "label",    id: "panels:label",              label: "Panel visibility" },
            { type: "checkbox", id: "panels:explorer:toggle",    label: "Explorer",    checked: true },
            { type: "checkbox", id: "panels:inspector:toggle",   label: "Inspector",   checked: true },
            { type: "checkbox", id: "panels:footer:toggle",      label: "Footer",      checked: true },
            { type: "separator", id: "panels:sep1" },
            { type: "checkbox", id: "panels:legend",            label: "Legend",       checked: false },
            { type: "checkbox", id: "panels:scene-info",        label: "Scene info",   checked: false, disabled: true },
            { type: "checkbox", id: "panels:diagnostics",       label: "Diagnostics",  checked: false, disabled: true },
          ],
        },
        {
          id: "view-dimension-frame",
          icon: icon(Ruler),
          label: "Frame",
          iconColor: "text-emerald-300",
          menu: [
            {
              type: "radio-group",
              id: "axes:scope",
              label: "Axes scope",
              value: "universe",
              items: [
                { value: "universe", label: "Universe scale" },
                { value: "object",   label: "Object scale" },
              ],
            },
            { type: "checkbox", id: "axes:wireframe", label: "Dimension frame", checked: false },
          ],
        },
        {
          id: "view-topography",
          icon: icon(Sparkles),
          label: "Topography",
          iconColor: "text-amber-300",
          disabled: true,
          menu: [
            { type: "label",  id: "topography:header", label: "Topography",  badge: "FDM only" },
            { type: "status", id: "topography:status", label: "Status",      value: "Unavailable for FEM explicit topology" },
          ],
        },
      ],
    },
  ],
};

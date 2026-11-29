"use client";

import { useRef, useSyncExternalStore, type ReactNode } from "react";
import {
  Box,
  Camera,
  ChartSpline,
  ChevronDown,
  CircleDashed,
  Crop,
  Crosshair,
  Ellipsis,
  FileDown,
  Grip,
  Hand,
  Layers,
  LayoutGrid,
  Maximize,
  MoveUpRight,
  Palette,
  Pentagon,
  Ruler,
  ScanSearch,
  SlidersHorizontal,
  Triangle,
  Waves,
  ZoomIn,
  ZoomOut,
} from "lucide-react";

import { useKernel } from "@/kernel/KernelContext";
import { isScalarSpatialQuantityId, quantityDisplayName } from "@/kernel/api/quantityIds";
import { normalizeTensorProjection } from "@/kernel/api/tensorFieldProjection";
import { createCommandContext } from "@/kernel/commands/commandContext";
import type { CommandContext } from "@/kernel/commands/commandTypes";
import { fieldMapSurfaceStore } from "@/kernel/visualization/fieldMapSurfaceStore";
import {
  PLANAR_ASPECT_MODES,
  formatPlanarAspectModeLabel,
  type PlanarAspectMode,
  type PlanarRasterSmoothingMode,
} from "@/kernel/visualization/planarSectionModel";
import { usePlanarActiveTool } from "@/kernel/visualization/planarToolStore";
import { Button } from "@/shared/ui/Button";
import { useToolbarRovingFocus } from "@/shared/ui/useToolbarRovingFocus";
import {
  DropdownMenu,
  DropdownMenuCheckboxItem,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuRadioGroup,
  DropdownMenuRadioItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/shared/ui/DropdownMenu";
import { Separator } from "@/shared/ui/Separator";
import { Tooltip, TooltipContent, TooltipProvider, TooltipTrigger } from "@/shared/ui/Tooltip";

import { PLANAR_SECTION_PLANES } from "../fieldMapPlaneCommands";
import { resolveActivePlanarFieldSpec } from "../model/activePlanarLayer";
import { fieldMapDisplayStore, useFieldMapDisplayOptions } from "../model/fieldMapDisplayStore";
import { MULTISLICE_MAX_PANELS, MULTISLICE_MIN_PANELS } from "../model/planarMultislice";
import { renderQuantitySymbol } from "../model/planarQuantitySymbol";

interface ToolbarItem {
  commandId: string;
  icon: ReactNode;
  label: string;
  shortLabel?: string;
  /** Key shown in the tooltip; the registered shortcut when one exists. */
  keyHint?: string;
}

const ICON_SIZE = 15;
const icon = (Icon: typeof Hand) => <Icon aria-hidden="true" data-icon="" size={ICON_SIZE} strokeWidth={1.75} />;

/** Section plane of the whole 2D view; the Inspector runs the same commands. */
const PLANES: readonly ToolbarItem[] = PLANAR_SECTION_PLANES.map((plane) => ({
  commandId: plane.commandId,
  icon: <span className="fm-planar-toolbar__plane-label">{plane.label}</span>,
  label: `Section plane ${plane.label}`,
}));

const COMPONENT_PRESETS: readonly { commandId: string; label: string; shortLabel: string; shortcut: string }[] = [
  { commandId: "field-map.component-direction", label: "Direction colour (HSL)", shortLabel: "Dir", shortcut: "V" },
  { commandId: "field-map.component-x", label: "X component", shortLabel: "x", shortcut: "X" },
  { commandId: "field-map.component-y", label: "Y component", shortLabel: "y", shortcut: "Y" },
  { commandId: "field-map.component-z", label: "Z component", shortLabel: "z", shortcut: "Z" },
  { commandId: "field-map.component-magnitude", label: "Magnitude |v|", shortLabel: "|v|", shortcut: "M" },
];

const TOOLS: readonly ToolbarItem[] = [
  { commandId: "field-map.tool.navigate", icon: icon(Hand), label: "Navigate" },
  { commandId: "field-map.tool.zoom-box", icon: icon(ScanSearch), label: "Zoom to box" },
  { commandId: "field-map.tool.crop", icon: icon(Crop), label: "Crop" },
  { commandId: "field-map.tool.inspect", icon: icon(Crosshair), label: "Inspect node" },
  { commandId: "field-map.tool.profile", icon: icon(ChartSpline), label: "Line profile" },
  { commandId: "field-map.tool.measure", icon: icon(Ruler), label: "Measure" },
];

const NAVIGATION: readonly ToolbarItem[] = [
  { commandId: "field-map.zoom-in", icon: icon(ZoomIn), label: "Zoom in", keyHint: "+" },
  { commandId: "field-map.zoom-out", icon: icon(ZoomOut), label: "Zoom out", keyHint: "−" },
  { commandId: "field-map.fit", icon: icon(Maximize), label: "Fit view", shortLabel: "Fit" },
];

const PRIMARY_OVERLAYS: readonly ToolbarItem[] = [
  { commandId: "field-map.toggle-vectors", icon: icon(MoveUpRight), label: "Vectors", shortLabel: "Vectors" },
  { commandId: "field-map.toggle-streamlines", icon: icon(Waves), label: "Field lines", shortLabel: "Lines" },
  { commandId: "field-map.toggle-mesh", icon: icon(Triangle), label: "Mesh", shortLabel: "Mesh" },
  { commandId: "field-map.toggle-boundaries", icon: icon(Pentagon), label: "Boundaries (FMCS v4)", shortLabel: "Bounds" },
  { commandId: "field-map.toggle-contours", icon: icon(CircleDashed), label: "Contours", shortLabel: "Iso" },
  { commandId: "field-map.toggle-multislice", icon: icon(LayoutGrid), label: "Slice panels", shortLabel: "Slices" },
  { commandId: "field-map.toggle-legend", icon: icon(Palette), label: "Legend" },
];

const SECONDARY_OVERLAYS: readonly ToolbarItem[] = [
  { commandId: "field-map.toggle-points", icon: icon(Grip), label: "Sample points" },
];

const EXPORTS: readonly ToolbarItem[] = [
  { commandId: "field-map.export-png", icon: icon(Camera), label: "Export PNG" },
  { commandId: "field-map.export-data", icon: icon(FileDown), label: "Export data (CSV)" },
];

const PANEL_COUNTS = Array.from(
  { length: MULTISLICE_MAX_PANELS - MULTISLICE_MIN_PANELS + 1 },
  (_, index) => String(MULTISLICE_MIN_PANELS + index),
);

const CONTOUR_LEVEL_OPTIONS = [3, 5, 7, 11, 15] as const;

const SMOOTHING_OPTIONS: readonly { value: PlanarRasterSmoothingMode; label: string }[] = [
  { value: "auto", label: "Auto (FDM crisp / FEM smooth)" },
  { value: "nearest", label: "Nearest (pixel-crisp)" },
  { value: "smooth", label: "Nodal Smooth (interpolated)" },
];

/**
 * Compact key of the presented profile fields the toolbar shows. Pan and zoom
 * update the presented profile every frame; a primitive snapshot keeps the
 * toolbar from re-rendering for them.
 */
function toolbarStateKey(): string {
  const { planar, sectionGeometry } = fieldMapSurfaceStore.get();
  if (!planar) return "";
  return JSON.stringify([
    planar.quantity_id,
    planar.component,
    planar.colormap,
    planar.source,
    planar.default_slice?.plane ?? null,
    planar.field_overlays?.map((layer) => [layer.id, layer.quantity_id, layer.component, layer.colormap, layer.visible]),
    planar.layers,
    planar.multislice?.enabled ?? false,
    planar.multislice?.position_fractions.length ?? 0,
    planar.viewport_colorbar_visible,
    sectionGeometry?.layerCount ?? null,
  ]);
}
const serverToolbarStateKey = () => "";
const serverCommandVersion = () => 0;

/**
 * Floating glass pill toolbar over the 2D viewport (2D-01, 2D-04).
 * Zero `overflow: hidden` clipping: uses `@container fm-field-map` tiers
 * (`>= 820px` labels, `< 820px` icons+chevrons, `< 560px` secondary actions
 * fold into the `⋯` Overlays & Export popover).
 */
export function PlanarToolbar() {
  const kernel = useKernel();
  const commands = kernel.commands;
  usePlanarActiveTool();
  useSyncExternalStore(fieldMapSurfaceStore.subscribe, toolbarStateKey, serverToolbarStateKey);
  useSyncExternalStore(commands.subscribe.bind(commands), commands.getVersion.bind(commands), serverCommandVersion);
  const displayOptions = useFieldMapDisplayOptions();

  const context = createCommandContext("ribbon", kernel, { sourceDetail: "field-map-toolbar" });
  const run = (commandId: string, input?: unknown) => {
    void commands.execute(commandId, context, input);
  };
  const planar = fieldMapSurfaceStore.get().planar;
  const activeField = planar
    ? resolveActivePlanarFieldSpec(planar, displayOptions.activeLayerId)
    : null;
  const fieldOverlays = planar?.field_overlays ?? [];
  const multisliceEnabled = planar?.multislice?.enabled ?? false;
  const panelCount = String(planar?.multislice?.position_fractions.length ?? 3);
  const panelsEnabled = commands.isEnabled("field-map.multislice-panels", context);
  const monitorId = planar?.source.kind === "monitor" ? planar.source.monitor_id : null;
  const isScalarActive = activeField?.quantityId
    ? isScalarSpatialQuantityId(activeField.quantityId) || normalizeTensorProjection(activeField.component) !== null
    : false;
  const toolbarRef = useRef<HTMLDivElement>(null);
  const toolbarKeyDown = useToolbarRovingFocus(toolbarRef, { deps: [context, monitorId, fieldOverlays.length] });

  const switchToDefaultSource = () => {
    if (!planar || !kernel.visualizationSync) return;
    kernel.visualizationSync.queuePatch({
      planar: { source: { kind: "default" }, crop: null },
    });
    void kernel.visualizationSync.flushNow?.();
  };

  return (
    <TooltipProvider delayDuration={300}>
      <div
        aria-label="2D view tools"
        className="fm-planar-toolbar"
        onKeyDown={toolbarKeyDown}
        ref={toolbarRef}
        role="toolbar"
      >
        {/* Active Layer & Component Pill (2D-04, 2D-06) */}
        {activeField?.quantityId ? (
          <>
            <div className="fm-planar-toolbar__group fm-planar-toolbar__layer-pill">
              <DropdownMenu modal={false}>
                <DropdownMenuTrigger asChild>
                  <Button
                    aria-label="Active field layer"
                    className="fm-planar-toolbar__button fm-planar-toolbar__menu-button"
                    size="sm"
                    type="button"
                    variant="ghost"
                  >
                    <Layers aria-hidden="true" data-icon="" size={14} strokeWidth={1.75} />
                    {renderQuantitySymbol(activeField.quantityId)}
                    <span className="fm-planar-toolbar__label">
                      {quantityDisplayName(activeField.quantityId).replace(/\s*\([^)]*\)$/, "")}
                    </span>
                    <ChevronDown aria-hidden="true" className="fm-planar-toolbar__chevron" size={12} />
                  </Button>
                </DropdownMenuTrigger>
                <DropdownMenuContent align="start" className="fm-planar-toolbar__menu">
                  <DropdownMenuLabel>
                    {fieldOverlays.length > 0 ? "Active field layer" : "Displayed field"}
                  </DropdownMenuLabel>
                  {fieldOverlays.length > 0 ? (
                    <DropdownMenuRadioGroup
                      value={activeField.layer?.id ?? ""}
                      onValueChange={(layerId) => fieldMapDisplayStore.setActiveLayerId(layerId)}
                    >
                      {fieldOverlays.map((layer) => (
                        <DropdownMenuRadioItem key={layer.id} value={layer.id}>
                          <span className="fm-planar-toolbar__menu-row">
                            <span>{quantityDisplayName(layer.quantity_id ?? activeField.quantityId)}</span>
                            <span className="fm-planar-toolbar__menu-meta">
                              {layer.view_scope?.kind === "airbox"
                                ? "Airbox"
                                : layer.view_scope?.kind === "monitor_target"
                                  ? "All"
                                  : layer.view_scope?.scope_id ?? layer.id}
                              {layer.visible === false ? " · hidden" : ""}
                            </span>
                          </span>
                        </DropdownMenuRadioItem>
                      ))}
                    </DropdownMenuRadioGroup>
                  ) : (
                    <DropdownMenuItem disabled>
                      {quantityDisplayName(activeField.quantityId)} ({activeField.component})
                    </DropdownMenuItem>
                  )}
                </DropdownMenuContent>
              </DropdownMenu>

              <div
                aria-label="Field component"
                className="fm-planar-toolbar__segment fm-planar-toolbar__component-seg"
              >
                {COMPONENT_PRESETS.map((preset) => {
                  const enabled = !isScalarActive && commands.isEnabled(preset.commandId, context);
                  const active = !isScalarActive && commands.isActive(preset.commandId, context);
                  const reason = isScalarActive
                    ? "Vector components apply to 3-component vector fields."
                    : commands.get(preset.commandId)?.disabledReason?.(context) ?? null;
                  const btn = (
                    <Button
                      aria-keyshortcuts={preset.shortcut}
                      aria-label={preset.label}
                      aria-pressed={active}
                      className="fm-planar-toolbar__button fm-planar-toolbar__segment-item fm-planar-toolbar__comp-btn"
                      data-active={active ? "" : undefined}
                      data-command-id={preset.commandId}
                      disabled={!enabled}
                      disabledReason={reason}
                      size="sm"
                      type="button"
                      variant="ghost"
                      onClick={() => run(preset.commandId)}
                    >
                      {preset.shortLabel}
                    </Button>
                  );
                  if (!enabled) return <span key={preset.commandId}>{btn}</span>;
                  return (
                    <Tooltip key={preset.commandId}>
                      <TooltipTrigger asChild>{btn}</TooltipTrigger>
                      <TooltipContent>{`${preset.label} (${preset.shortcut})`}</TooltipContent>
                    </Tooltip>
                  );
                })}
              </div>
            </div>
            <Separator className="fm-planar-toolbar__separator" orientation="vertical" />
          </>
        ) : null}

        {/* Section Plane XY | XZ | YZ (+ clickable PlanarMonitor chip when monitor is active) */}
        <div
          aria-label="Section plane"
          className="fm-planar-toolbar__group fm-planar-toolbar__segment"
          role="radiogroup"
        >
          {PLANES.map((item) => (
            <ToolbarButton context={context} item={item} key={item.commandId} kind="radio" segmented onRun={run} />
          ))}
        </div>

        {monitorId ? (
          <div className="fm-planar-toolbar__monitor-chip" data-planar-monitor-chip="">
            <Tooltip>
              <TooltipTrigger asChild>
                <Button
                  aria-label={`Show monitor ${monitorId} frame in 3D`}
                  className="fm-planar-toolbar__button fm-planar-toolbar__monitor-btn"
                  size="sm"
                  type="button"
                  variant="ghost"
                  onClick={() => run("planar-monitor.show-frame-3d", { monitorId })}
                >
                  <Box aria-hidden="true" data-icon="" size={13} strokeWidth={1.8} />
                  <span className="fm-planar-toolbar__monitor-name">{monitorId}</span>
                  <span className="fm-planar-toolbar__label">Show in 3D</span>
                </Button>
              </TooltipTrigger>
              <TooltipContent>Show PlanarMonitor frame in 3D viewport</TooltipContent>
            </Tooltip>
            <Button
              aria-label="Return to default section plane"
              className="fm-planar-toolbar__button fm-planar-toolbar__monitor-reset"
              size="sm"
              type="button"
              variant="ghost"
              onClick={switchToDefaultSource}
            >
              Default
            </Button>
          </div>
        ) : null}

        <Separator className="fm-planar-toolbar__separator" orientation="vertical" />

        {/* Canvas Interaction Tools (H B C I P R) */}
        <div
          aria-label="Canvas tool"
          className="fm-planar-toolbar__group fm-planar-toolbar__segment"
          role="radiogroup"
        >
          {TOOLS.map((item) => (
            <ToolbarButton context={context} item={item} key={item.commandId} kind="radio" segmented onRun={run} />
          ))}
        </div>

        <Separator className="fm-planar-toolbar__separator" data-collapsible="" orientation="vertical" />

        {/* Overlays Group (Vectors, Streamlines, Mesh, Boundaries [FMCS v4], Contours, Multislice, Legend) */}
        <div
          aria-label="View layers"
          className="fm-planar-toolbar__group"
          data-collapsible=""
          role="group"
        >
          {PRIMARY_OVERLAYS.map((item) => (
            <ToolbarButton context={context} item={item} key={item.commandId} kind="toggle" showLabel onRun={run} />
          ))}
        </div>

        <Separator className="fm-planar-toolbar__separator" data-collapsible="" orientation="vertical" />

        {/* Aspect Mode Selector (2D-03 thin-film aspect fix) & Navigation (Zoom + Fit) */}
        <div aria-label="Navigation" className="fm-planar-toolbar__group" role="group">
          <DropdownMenu modal={false}>
            <DropdownMenuTrigger asChild>
              <Button
                aria-label="Cross-section aspect mode"
                aria-pressed={displayOptions.aspectMode !== "1:1"}
                className="fm-planar-toolbar__button fm-planar-toolbar__menu-button"
                data-active={displayOptions.aspectMode !== "1:1" ? "" : undefined}
                data-planar-aspect-trigger={displayOptions.aspectMode}
                size="sm"
                type="button"
                variant="ghost"
              >
                <SlidersHorizontal aria-hidden="true" data-icon="" size={14} strokeWidth={1.75} />
                <span className="fm-planar-toolbar__current">
                  {formatPlanarAspectModeLabel(displayOptions.aspectMode)}
                </span>
                <ChevronDown aria-hidden="true" className="fm-planar-toolbar__chevron" size={12} />
              </Button>
            </DropdownMenuTrigger>
            <DropdownMenuContent align="end" className="fm-planar-toolbar__menu">
              <DropdownMenuLabel>Aspect scale (thin-film exaggeration)</DropdownMenuLabel>
              <DropdownMenuRadioGroup
                value={displayOptions.aspectMode}
                onValueChange={(value) => run("field-map.set-aspect-mode", { mode: value as PlanarAspectMode })}
              >
                {PLANAR_ASPECT_MODES.map((mode) => (
                  <DropdownMenuRadioItem key={mode} value={mode}>
                    {mode === "1:1"
                      ? "1:1 (true geometry)"
                      : mode === "fill"
                        ? "Fill viewport (stretch)"
                        : `${formatPlanarAspectModeLabel(mode)} thin-axis scale`}
                  </DropdownMenuRadioItem>
                ))}
              </DropdownMenuRadioGroup>
            </DropdownMenuContent>
          </DropdownMenu>

          {NAVIGATION.map((item) => (
            <ToolbarButton
              context={context}
              item={item}
              key={item.commandId}
              kind="action"
              showLabel={item.commandId === "field-map.fit"}
              onRun={run}
            />
          ))}
        </div>

        <Separator className="fm-planar-toolbar__separator fm-planar-toolbar__export-separator" data-collapsible="" orientation="vertical" />

        {/* Export Group (folds into ⋯ menu on < 560px) */}
        <div aria-label="Export" className="fm-planar-toolbar__group fm-planar-toolbar__export" data-collapsible="" role="group">
          {EXPORTS.map((item) => (
            <ToolbarButton context={context} item={item} key={item.commandId} kind="action" onRun={run} />
          ))}
        </div>

        {/* Always-reachable Overlays, Rendering & Export Popover (⋯) */}
        <DropdownMenu modal={false}>
          <DropdownMenuTrigger asChild>
            <Button
              aria-label="More 2D view options"
              className="fm-planar-toolbar__button fm-planar-toolbar__more"
              size="icon"
              type="button"
              variant="ghost"
            >
              <Ellipsis aria-hidden="true" size={ICON_SIZE} />
            </Button>
          </DropdownMenuTrigger>
          <DropdownMenuContent align="end" className="fm-planar-toolbar__menu">
            <DropdownMenuLabel>Overlays</DropdownMenuLabel>
            {[...PRIMARY_OVERLAYS, ...SECONDARY_OVERLAYS].map((item) => {
              const enabled = commands.isEnabled(item.commandId, context);
              const active = commands.isActive(item.commandId, context);
              return (
                <DropdownMenuCheckboxItem
                  checked={active}
                  disabled={!enabled}
                  key={item.commandId}
                  onCheckedChange={() => run(item.commandId)}
                >
                  {item.label}
                </DropdownMenuCheckboxItem>
              );
            })}
            <DropdownMenuSeparator />
            <DropdownMenuLabel>Iso-contour levels</DropdownMenuLabel>
            <DropdownMenuRadioGroup
              value={String(displayOptions.contourLevels)}
              onValueChange={(value) => run("field-map.set-contour-levels", { levels: Number(value) })}
            >
              {CONTOUR_LEVEL_OPTIONS.map((levels) => (
                <DropdownMenuRadioItem key={levels} value={String(levels)}>
                  {`${levels} contour levels`}
                </DropdownMenuRadioItem>
              ))}
            </DropdownMenuRadioGroup>
            <DropdownMenuSeparator />
            <DropdownMenuLabel>Raster interpolation</DropdownMenuLabel>
            <DropdownMenuRadioGroup
              value={displayOptions.rasterSmoothing}
              onValueChange={(value) =>
                run("field-map.set-raster-smoothing", { mode: value as PlanarRasterSmoothingMode })}
            >
              {SMOOTHING_OPTIONS.map((option) => (
                <DropdownMenuRadioItem key={option.value} value={option.value}>
                  {option.label}
                </DropdownMenuRadioItem>
              ))}
            </DropdownMenuRadioGroup>
            <DropdownMenuSeparator />
            <DropdownMenuLabel>Slice panels</DropdownMenuLabel>
            <DropdownMenuRadioGroup
              value={multisliceEnabled ? panelCount : ""}
              onValueChange={(value) => run("field-map.multislice-panels", { count: Number(value) })}
            >
              {PANEL_COUNTS.map((count) => (
                <DropdownMenuRadioItem disabled={!panelsEnabled} key={count} value={count}>
                  {`${count} panels`}
                </DropdownMenuRadioItem>
              ))}
            </DropdownMenuRadioGroup>
            <DropdownMenuSeparator />
            <DropdownMenuItem onSelect={() => run("field-map.reset-view")}>Reset view</DropdownMenuItem>
            {EXPORTS.map((item) => (
              <DropdownMenuItem
                disabled={!commands.isEnabled(item.commandId, context)}
                key={item.commandId}
                onSelect={() => run(item.commandId)}
              >
                {item.label}
              </DropdownMenuItem>
            ))}
          </DropdownMenuContent>
        </DropdownMenu>
      </div>
    </TooltipProvider>
  );
}

function ToolbarButton({
  context,
  item,
  kind,
  onRun,
  segmented = false,
  showLabel = false,
}: {
  context: CommandContext;
  item: ToolbarItem;
  kind: "action" | "radio" | "toggle";
  onRun: (commandId: string) => void;
  segmented?: boolean;
  showLabel?: boolean;
}) {
  const { commands } = useKernel();
  const command = commands.get(item.commandId);
  const enabled = command ? commands.isEnabled(item.commandId, context) : false;
  const active = command ? commands.isActive(item.commandId, context) : false;
  const reason = !command
    ? "This command is not available in this workspace."
    : enabled
      ? null
      : command.disabledReason?.(context) ?? "Unavailable for the current 2D view.";
  const shortcut = command?.shortcut ?? item.keyHint;
  const tooltip = shortcut ? `${item.label} (${shortcut})` : item.label;
  const stateProps = kind === "radio"
    ? { "aria-checked": active, role: "radio" as const }
    : kind === "toggle"
      ? { "aria-pressed": active }
      : {};
  const hasVisibleLabel = showLabel && Boolean(item.shortLabel);
  const button = (
    <Button
      aria-keyshortcuts={command?.shortcut}
      aria-label={item.label}
      className={[
        "fm-planar-toolbar__button",
        segmented ? "fm-planar-toolbar__segment-item" : null,
        hasVisibleLabel ? "fm-planar-toolbar__button--labeled" : null,
      ].filter(Boolean).join(" ")}
      data-active={active ? "" : undefined}
      data-command-id={item.commandId}
      disabled={!enabled}
      disabledReason={reason}
      size={hasVisibleLabel ? "sm" : "icon"}
      type="button"
      variant="ghost"
      onClick={() => onRun(item.commandId)}
      {...stateProps}
    >
      {item.icon}
      {hasVisibleLabel ? <span className="fm-planar-toolbar__label">{item.shortLabel}</span> : null}
    </Button>
  );
  if (!enabled) return button;
  return (
    <Tooltip>
      <TooltipTrigger asChild>{button}</TooltipTrigger>
      <TooltipContent>{tooltip}</TooltipContent>
    </Tooltip>
  );
}

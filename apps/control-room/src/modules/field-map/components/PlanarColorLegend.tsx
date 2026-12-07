"use client";

import { useEffect, useRef, useState, type HTMLAttributes } from "react";
import { EyeOff, GripHorizontal, PanelBottom, PanelRight, PictureInPicture2 } from "lucide-react";

import { quantityDisplayName } from "@/kernel/api/quantityIds";
import { directionHslSrgb, isDirectionColormap } from "@/shared/visualization/directionColor";
import { formatValueWithUnit } from "@/shared/domain/physics/displayUnits";
import {
  SCALAR_COLOR_PALETTE_ITEMS,
  normalizeScalarColorPalette,
  scalarColorPaletteGradientCss,
} from "@/shared/visualization/scalarColorPalette";

import { renderQuantitySymbol } from "../model/planarQuantitySymbol";

export type PlanarColorRangeMode = "auto" | "symmetric" | "manual";
export type PlanarColorbarLayout = "floating" | "docked-right" | "docked-bottom";

export interface PlanarColorRangeUpdate {
  mode: PlanarColorRangeMode;
  min: number | null;
  max: number | null;
}

export interface PlanarColorLegendProps {
  /** One compact card of a layer stack (plan §2.1 C). */
  compact?: boolean;
  /** Visual placement/shape: embedded outside (`docked-right` / `docked-bottom`) or overlay (`floating`). */
  layout?: PlanarColorbarLayout;
  targetLabel?: string;
  colormap: string;
  component: string;
  legendUnit: string;
  probeScale: number;
  quantityId: string;
  range: { max: number; min: number } | null;
  rangeMode?: PlanarColorRangeMode;
  rangeState?: "current" | "pending" | "stale-compatible" | "unavailable";
  onRangeChange?: (next: PlanarColorRangeUpdate) => void;
  onColormapChange?: (colormap: string) => void;
  onLayoutChange?: (next: PlanarColorbarLayout) => void;
  onHide?: () => void;
  dragHandleProps?: HTMLAttributes<HTMLElement>;
}

const RANGE_MODE_ITEMS: readonly { mode: PlanarColorRangeMode; label: string; title: string }[] = [
  { mode: "auto", label: "Auto", title: "Automatic data range" },
  { mode: "symmetric", label: "Sym", title: "Symmetric around zero" },
  { mode: "manual", label: "Man", title: "Manual min/max limits" },
];

function formatColorbarLimit(value: number, unit: string): string {
  if (!Number.isFinite(value)) return "—";
  const abs = Math.abs(value);
  const unitLabel = unit.trim();
  const suffix = unitLabel && unitLabel !== "1" ? ` ${unitLabel}` : "";
  if (abs !== 0 && (abs >= 1e5 || abs < 1e-3)) {
    const exp = value.toExponential(2).replace("e+", "e");
    return `${exp}${suffix}`;
  }
  return formatValueWithUnit(value, unit);
}

function isOpaqueAnalysisQuantityId(quantityId: string): boolean {
  return quantityId.startsWith("analysis:");
}

export function PlanarColorLegend({
  compact = false,
  layout = "floating",
  targetLabel,
  colormap,
  component,
  legendUnit,
  probeScale,
  quantityId,
  range,
  rangeMode = "auto",
  rangeState,
  onRangeChange,
  onColormapChange,
  onLayoutChange,
  onHide,
  dragHandleProps,
}: PlanarColorLegendProps) {
  const [editingBound, setEditingBound] = useState<"min" | "max" | null>(null);
  const [draftText, setDraftText] = useState("");

  if (isDirectionColormap(colormap)) {
    return (
      <PlanarDirectionLegend
        compact={compact}
        dragHandleProps={dragHandleProps}
        layout={layout}
        quantityId={quantityId}
        targetLabel={targetLabel}
        onHide={onHide}
        onLayoutChange={onLayoutChange}
      />
    );
  }

  const rangeLabel = resolvePlanarColorRangeLabel(range, rangeState);
  const safeScale = Number.isFinite(probeScale) && probeScale !== 0 ? probeScale : 1;
  const minDisplay = range ? formatColorbarLimit(range.min * safeScale, legendUnit) : "—";
  const maxDisplay = range ? formatColorbarLimit(range.max * safeScale, legendUnit) : "—";
  const unitDisplay = legendUnit || "1";
  const opaqueQty = isOpaqueAnalysisQuantityId(quantityId);
  const displayQtyName = opaqueQty
    ? (targetLabel ?? "Mode field")
    : quantityDisplayName(quantityId);
  const isVerticalDock = layout === "docked-right";
  const isHorizontalDock = layout === "docked-bottom";
  const nextCycleLayout: PlanarColorbarLayout =
    layout === "docked-right"
      ? "docked-bottom"
      : layout === "docked-bottom"
        ? "floating"
        : "docked-right";
  const nextCycleTitle =
    nextCycleLayout === "docked-bottom"
      ? "Dock colorbar horizontally below"
      : nextCycleLayout === "floating"
        ? "Undock colorbar to floating overlay (Flow)"
        : "Dock colorbar outside on right (Embedded)";

  const beginEdit = (bound: "min" | "max") => {
    if (!onRangeChange || !range) return;
    const raw = (bound === "min" ? range.min : range.max) * safeScale;
    setDraftText(Number.isFinite(raw) ? String(Number(raw.toPrecision(5))) : "");
    setEditingBound(bound);
  };

  const commitEdit = () => {
    if (!editingBound || !onRangeChange || !range) {
      setEditingBound(null);
      return;
    }
    const parsedDisplay = Number(draftText.trim());
    if (!Number.isFinite(parsedDisplay)) {
      setEditingBound(null);
      return;
    }
    const canonical = parsedDisplay / safeScale;
    const nextMin = editingBound === "min" ? canonical : range.min;
    const nextMax = editingBound === "max" ? canonical : range.max;
    if (Number.isFinite(nextMin) && Number.isFinite(nextMax) && nextMax > nextMin) {
      onRangeChange({ mode: "manual", min: nextMin, max: nextMax });
    }
    setEditingBound(null);
  };

  const cycleColormap = () => {
    if (!onColormapChange) return;
    const current = normalizeScalarColorPalette(colormap);
    const index = SCALAR_COLOR_PALETTE_ITEMS.findIndex((item) => item.value === current);
    const next = SCALAR_COLOR_PALETTE_ITEMS[(index + 1) % SCALAR_COLOR_PALETTE_ITEMS.length];
    if (next) onColormapChange(next.value);
  };

  const handleModeClick = (mode: PlanarColorRangeMode) => {
    if (!onRangeChange) return;
    if (mode === "manual") {
      if (range && range.max > range.min) {
        onRangeChange({ mode: "manual", min: range.min, max: range.max });
      } else {
        onRangeChange({ mode: "manual", min: -1, max: 1 });
      }
      return;
    }
    onRangeChange({ mode, min: null, max: null });
  };

  const renderLimitControl = (bound: "min" | "max", display: string) => {
    const labelText = bound === "min" ? "Minimum color range" : "Maximum color range";
    const editAria = bound === "min" ? `Edit minimum limit (${display})` : `Edit maximum limit (${display})`;
    const editTitle = bound === "min" ? "Click to edit minimum limit" : "Click to edit maximum limit";
    if (editingBound === bound) {
      return (
        <input
          aria-label={labelText}
          autoFocus
          className="fm-field-map__colorbar-input"
          inputMode="decimal"
          type="text"
          value={draftText}
          onBlur={commitEdit}
          onChange={(event) => setDraftText(event.target.value)}
          onKeyDown={(event) => {
            if (event.key === "Enter") {
              event.preventDefault();
              commitEdit();
            } else if (event.key === "Escape") {
              event.preventDefault();
              setEditingBound(null);
            }
          }}
        />
      );
    }
    if (onRangeChange && range) {
      return (
        <button
          aria-label={editAria}
          className={`fm-field-map__colorbar-limit fm-field-map__colorbar-limit--${bound} fm-field-map__colorbar-limit--editable`}
          data-export-annotation-text=""
          title={editTitle}
          type="button"
          onClick={() => beginEdit(bound)}
        >
          <span>{display}</span>
        </button>
      );
    }
    return (
      <span
        className={`fm-field-map__colorbar-limit fm-field-map__colorbar-limit--${bound}`}
        data-export-annotation-text=""
      >
        {display}
      </span>
    );
  };

  const renderRamp = (direction: "to right" | "to top") => (
    <span
      aria-hidden={!onColormapChange}
      className={`fm-field-map__colorbar-ramp${direction === "to top" ? " fm-field-map__colorbar-ramp--vertical" : ""}`}
      data-colormap={colormap}
      data-export-annotation-ramp=""
      data-interactive={onColormapChange ? "true" : undefined}
      role={onColormapChange ? "button" : undefined}
      tabIndex={onColormapChange ? 0 : undefined}
      title={onColormapChange ? `Colormap: ${colormap} (click to cycle)` : undefined}
      style={{ background: scalarColorPaletteGradientCss(colormap, direction) }}
      onClick={onColormapChange ? cycleColormap : undefined}
      onKeyDown={onColormapChange ? (event) => {
        if (event.key === "Enter" || event.key === " ") {
          event.preventDefault();
          cycleColormap();
        }
      } : undefined}
    />
  );

  const renderModeButtons = () =>
    onRangeChange ? (
      <div aria-label="Color range mode" className="fm-field-map__colorbar-modes" role="group">
        {RANGE_MODE_ITEMS.map((item) => (
          <button
            aria-pressed={rangeMode === item.mode}
            className="fm-field-map__colorbar-mode-btn"
            key={item.mode}
            title={item.title}
            type="button"
            onClick={() => handleModeClick(item.mode)}
          >
            {item.label}
          </button>
        ))}
      </div>
    ) : null;

  const renderChromeActions = () =>
    onLayoutChange || onHide ? (
      <div className="fm-field-map__colorbar-actions">
        {onLayoutChange ? (
          <button
            aria-label={nextCycleTitle}
            className="fm-field-map__colorbar-icon-btn"
            title={nextCycleTitle}
            type="button"
            onClick={() => onLayoutChange(nextCycleLayout)}
          >
            {nextCycleLayout === "docked-bottom" ? (
              <PanelBottom aria-hidden="true" size={11} />
            ) : nextCycleLayout === "floating" ? (
              <PictureInPicture2 aria-hidden="true" size={11} />
            ) : (
              <PanelRight aria-hidden="true" size={11} />
            )}
          </button>
        ) : null}
        {onHide ? (
          <button
            aria-label="Hide colorbar"
            className="fm-field-map__colorbar-icon-btn"
            title="Hide colorbar"
            type="button"
            onClick={onHide}
          >
            <EyeOff aria-hidden="true" size={11} />
          </button>
        ) : null}
      </div>
    ) : null;

  if (isVerticalDock) {
    return (
      <aside
        aria-label={targetLabel ? `${targetLabel} color range` : "Scalar color range"}
        className="fm-field-map__colorbar fm-field-map__colorbar--docked-right"
        data-colorbar-layout="docked-right"
      >
        <div className="fm-field-map__colorbar-dock-top">
          <span className="fm-field-map__colorbar-dock-title" data-export-annotation-text="" title={displayQtyName}>
            {opaqueQty ? component : renderQuantitySymbol(quantityId)}
          </span>
          {renderChromeActions()}
        </div>
        {unitDisplay && unitDisplay !== "1" ? (
          <span className="fm-field-map__colorbar-unit fm-field-map__colorbar-dock-unit" title="Display unit">
            {unitDisplay}
          </span>
        ) : null}
        <div className="fm-field-map__colorbar-vertical-track">
          {renderLimitControl("max", maxDisplay)}
          {renderRamp("to top")}
          {renderLimitControl("min", minDisplay)}
        </div>
        {renderModeButtons()}
      </aside>
    );
  }

  if (isHorizontalDock) {
    return (
      <aside
        aria-label={targetLabel ? `${targetLabel} color range` : "Scalar color range"}
        className="fm-field-map__colorbar fm-field-map__colorbar--docked-bottom"
        data-colorbar-layout="docked-bottom"
      >
        <div className="fm-field-map__colorbar-dock-id">
          <span className="fm-field-map__colorbar-quantity" data-export-annotation-text="" title={displayQtyName}>
            {opaqueQty ? displayQtyName : renderQuantitySymbol(quantityId)}
          </span>
          <span className="fm-field-map__colorbar-component">{component}</span>
          {unitDisplay && unitDisplay !== "1" ? (
            <span className="fm-field-map__colorbar-unit">{unitDisplay}</span>
          ) : null}
        </div>
        <div className="fm-field-map__colorbar-row">
          {renderLimitControl("min", minDisplay)}
          {renderRamp("to right")}
          {renderLimitControl("max", maxDisplay)}
        </div>
        {renderModeButtons()}
        {renderChromeActions()}
      </aside>
    );
  }

  return (
    <aside
      aria-label={targetLabel ? `${targetLabel} color range` : "Scalar color range"}
      className={`fm-field-map__colorbar${compact ? " fm-field-map__colorbar--compact" : ""}`}
      data-colorbar-layout="floating"
    >
      <div
        className={`fm-field-map__colorbar-header${dragHandleProps ? " fm-field-map__colorbar-header--draggable" : ""}`}
        {...dragHandleProps}
      >
        <div className="fm-field-map__colorbar-identity">
          {dragHandleProps ? (
            <GripHorizontal aria-hidden="true" className="fm-field-map__colorbar-grip" size={12} />
          ) : null}
          {!opaqueQty ? (
            <span className="fm-field-map__colorbar-context">{targetLabel ?? "2D field"}</span>
          ) : null}
          <span className="fm-field-map__colorbar-quantity" data-export-annotation-text="" title={displayQtyName}>
            {opaqueQty ? (
              displayQtyName
            ) : (
              <>
                {renderQuantitySymbol(quantityId)}{" "}
                <span className="fm-field-map__colorbar-quantity-name">
                  {displayQtyName}
                </span>
              </>
            )}
          </span>
          <span className="fm-field-map__colorbar-component">{component}</span>
        </div>
        <div className="fm-field-map__colorbar-header-right">
          {unitDisplay && unitDisplay !== "1" ? (
            <span className="fm-field-map__colorbar-unit" title="Display unit">
              {unitDisplay}
            </span>
          ) : !opaqueQty ? (
            <span className="fm-field-map__colorbar-unit" title="Display unit">
              {unitDisplay}
            </span>
          ) : null}
          {renderChromeActions()}
        </div>
      </div>

      <div className="fm-field-map__colorbar-range">
        <span className="fm-field-map__colorbar-range-label">{rangeLabel}</span>
        <div className="fm-field-map__colorbar-row">
          {renderLimitControl("min", minDisplay)}
          {renderRamp("to right")}
          {renderLimitControl("max", maxDisplay)}
        </div>

        {renderModeButtons()}
      </div>
    </aside>
  );
}

function resolvePlanarColorRangeLabel(
  range: { max: number; min: number } | null,
  rangeState: PlanarColorLegendProps["rangeState"],
): string {
  if (rangeState === "stale-compatible") {
    return range ? "Previous compatible range" : "Loading field range";
  }
  if (rangeState === "pending") return "Loading field range";
  if (rangeState === "unavailable") return "Field range unavailable";
  if (rangeState === "current") {
    return range ? "Rendered range" : "Field range unavailable";
  }
  return range ? "Rendered range" : "Loading field range";
}

const DIRECTION_SWATCH_PX = 56;

function DirectionHemisphere({
  sign,
  label,
  showCardinalAxes = false,
}: {
  sign: 1 | -1;
  label: string;
  showCardinalAxes?: boolean;
}) {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  useEffect(() => {
    const canvas = canvasRef.current;
    const context = canvas?.getContext("2d");
    if (!canvas || !context) return;
    const size = DIRECTION_SWATCH_PX * 2;
    canvas.width = size;
    canvas.height = size;
    const image = context.createImageData(size, size);
    const half = size / 2;
    for (let row = 0; row < size; row += 1) {
      for (let column = 0; column < size; column += 1) {
        const x = (column + 0.5 - half) / half;
        const y = (half - row - 0.5) / half;
        const radius = Math.hypot(x, y);
        if (radius > 1) continue;
        const [red, green, blue] = directionHslSrgb(x, y, sign * Math.sqrt(1 - radius * radius));
        const offset = (row * size + column) * 4;
        image.data[offset] = Math.round(red * 255);
        image.data[offset + 1] = Math.round(green * 255);
        image.data[offset + 2] = Math.round(blue * 255);
        image.data[offset + 3] = 255;
      }
    }
    context.putImageData(image, 0, 0);
  }, [sign]);
  return (
    <figure className="fm-field-map__direction-hemisphere">
      <div className={showCardinalAxes ? "fm-field-map__direction-wheel fm-field-map__direction-wheel--labeled" : "fm-field-map__direction-wheel"}>
        {showCardinalAxes ? (
          <>
            <span aria-hidden="true" className="fm-field-map__wheel-axis fm-field-map__wheel-axis--py">+y</span>
            <span aria-hidden="true" className="fm-field-map__wheel-axis fm-field-map__wheel-axis--px">+x</span>
            <span aria-hidden="true" className="fm-field-map__wheel-axis fm-field-map__wheel-axis--my">−y</span>
            <span aria-hidden="true" className="fm-field-map__wheel-axis fm-field-map__wheel-axis--mx">−x</span>
          </>
        ) : null}
        <canvas
          aria-hidden="true"
          className="fm-field-map__direction-swatch"
          ref={canvasRef}
        />
      </div>
      <figcaption>{label}</figcaption>
    </figure>
  );
}

/**
 * Legend of the mumax3 direction wheel: hue is the in-plane angle in the world
 * XY plane (+X red), lightness the z component (+Z white, -Z black), with
 * explicit +x / +y / −x / −y cardinal axis labels (2D-05).
 */
function PlanarDirectionLegend({
  compact,
  layout = "floating",
  quantityId,
  targetLabel,
  onLayoutChange,
  onHide,
  dragHandleProps,
}: {
  compact: boolean;
  layout?: PlanarColorbarLayout;
  quantityId: string;
  targetLabel?: string;
  onLayoutChange?: (next: PlanarColorbarLayout) => void;
  onHide?: () => void;
  dragHandleProps?: HTMLAttributes<HTMLElement>;
}) {
  const opaqueQty = isOpaqueAnalysisQuantityId(quantityId);
  const name = opaqueQty ? (targetLabel ?? "Mode direction") : quantityDisplayName(quantityId);
  const nextCycleLayout: PlanarColorbarLayout =
    layout === "docked-right"
      ? "docked-bottom"
      : layout === "docked-bottom"
        ? "floating"
        : "docked-right";
  const layoutClass =
    layout === "docked-right"
      ? " fm-field-map__colorbar--docked-right"
      : layout === "docked-bottom"
        ? " fm-field-map__colorbar--docked-bottom"
        : "";
  return (
    <aside
      aria-label={`${name} direction colours: hue is the in-plane angle in the XY plane (+x, +y, −x, −y), lightness is the z component`}
      className={`fm-field-map__colorbar fm-field-map__colorbar--direction${compact ? " fm-field-map__colorbar--compact" : ""}${layoutClass}`}
      data-colorbar-layout={layout}
    >
      <div
        className={`fm-field-map__colorbar-header${dragHandleProps ? " fm-field-map__colorbar-header--draggable" : ""}`}
        {...dragHandleProps}
      >
        <div className="fm-field-map__colorbar-identity">
          {!opaqueQty ? (
            <span className="fm-field-map__colorbar-context">{targetLabel ?? "2D field"}</span>
          ) : null}
          <span className="fm-field-map__colorbar-quantity" title={name}>
            {opaqueQty ? (
              name
            ) : (
              <>
                {renderQuantitySymbol(quantityId)}{" "}
                <span className="fm-field-map__colorbar-quantity-name">{name}</span>
              </>
            )}
          </span>
          <span className="fm-field-map__colorbar-component">direction</span>
        </div>
        <div className="fm-field-map__colorbar-header-right">
          {layout === "floating" ? (
            <span className="fm-field-map__colorbar-unit">unit vector</span>
          ) : null}
          {onLayoutChange || onHide ? (
            <div className="fm-field-map__colorbar-actions">
              {onLayoutChange ? (
                <button
                  aria-label="Switch colorbar layout"
                  className="fm-field-map__colorbar-icon-btn"
                  title="Switch colorbar layout"
                  type="button"
                  onClick={() => onLayoutChange(nextCycleLayout)}
                >
                  {nextCycleLayout === "docked-bottom" ? (
                    <PanelBottom aria-hidden="true" size={11} />
                  ) : nextCycleLayout === "floating" ? (
                    <PictureInPicture2 aria-hidden="true" size={11} />
                  ) : (
                    <PanelRight aria-hidden="true" size={11} />
                  )}
                </button>
              ) : null}
              {onHide ? (
                <button
                  aria-label="Hide colorbar"
                  className="fm-field-map__colorbar-icon-btn"
                  title="Hide colorbar"
                  type="button"
                  onClick={onHide}
                >
                  <EyeOff aria-hidden="true" size={11} />
                </button>
              ) : null}
            </div>
          ) : null}
        </div>
      </div>
      <div className="fm-field-map__direction-legend">
        <DirectionHemisphere label="+z (z > 0)" showCardinalAxes sign={1} />
        <DirectionHemisphere label="−z (z < 0)" sign={-1} />
        {compact || layout !== "floating" ? null : (
          <p className="fm-field-map__direction-note">
            Hue: angle in XY (+x red, +y green, −x cyan, −y violet). Lightness: z (+z white, −z black).
          </p>
        )}
      </div>
    </aside>
  );
}

export interface PlanarLayerLegendEntry {
  id: string;
  colormap: string;
  component: string;
  legendUnit: string;
  probeScale: number;
  quantityId: string;
  range: { max: number; min: number } | null;
  rangeMode?: PlanarColorRangeMode;
  targetLabel: string;
}

/**
 * Legend of the field layer stack: one compact card per drawn layer, in list
 * order (top layer first). The toolbar legend toggle
 * (`planar.viewport_colorbar_visible`) hides the whole stack.
 */
export function PlanarLayerLegendList({
  layers,
  onLayerColormapChange,
  onLayerRangeChange,
  rangeState,
  visible,
}: {
  layers: readonly PlanarLayerLegendEntry[];
  onLayerColormapChange?: (layerId: string, colormap: string) => void;
  onLayerRangeChange?: (layerId: string, next: PlanarColorRangeUpdate) => void;
  rangeState?: PlanarColorLegendProps["rangeState"];
  visible: boolean;
}) {
  if (!visible || layers.length === 0) return null;
  return (
    <div aria-label="Field layer legends" className="fm-field-map__layer-legends" role="group">
      {layers.map((layer) => (
        <PlanarColorLegend
          key={layer.id}
          compact
          colormap={layer.colormap}
          component={layer.component}
          legendUnit={layer.legendUnit}
          probeScale={layer.probeScale}
          quantityId={layer.quantityId}
          range={layer.range}
          rangeMode={layer.rangeMode}
          rangeState={rangeState}
          targetLabel={layer.targetLabel}
          onColormapChange={onLayerColormapChange ? (colormap) => onLayerColormapChange(layer.id, colormap) : undefined}
          onRangeChange={onLayerRangeChange ? (next) => onLayerRangeChange(layer.id, next) : undefined}
        />
      ))}
    </div>
  );
}

"use client";

import { useMemo, useRef, useState, type PointerEventHandler, type ReactNode } from "react";

import { cn } from "@/shared/utils/className";

import {
  PlanarColorLegend,
  type PlanarColorbarLayout,
  type PlanarColorRangeMode,
  type PlanarColorRangeUpdate,
} from "./components/PlanarColorLegend";
import {
  buildFieldMapRenderModel,
  projectPlanarVectors,
  resolvePlanarRenderRangePolicy,
  type PlanarFrame,
} from "./model/fieldMapRenderModel";
import { PlanarSurface } from "./renderer/PlanarSurface";
import type { PlanarInteraction } from "./renderer/planarInteraction";

export type StandalonePlanarPlane = "xy" | "xz" | "yz";
export type StandaloneColorbarCorner =
  | "top-right"
  | "top-left"
  | "bottom-right"
  | "bottom-left";

export interface StandalonePlanarFieldViewerProps {
  /** Physical slice bounds `[uMin, uMax, vMin, vMax]` in metres. */
  readonly bounds: readonly [number, number, number, number];
  readonly plane: StandalonePlanarPlane;
  readonly sliceCoordinate?: number;
  readonly resolution: readonly [number, number];
  readonly scalar: Float32Array | Float64Array;
  readonly mask: Uint8Array;
  /** Optional world-frame 3-component vectors per pixel (`nu * nv * 3`). */
  readonly worldVectors?: Float32Array | Float64Array | null;
  readonly quantityId: string;
  readonly canonicalUnit: string;
  readonly component: string;
  readonly colormap: string;
  readonly rangeMode: PlanarColorRangeMode;
  readonly rangeMin?: number | null;
  readonly rangeMax?: number | null;
  /** Resolved render envelope; rangeMode remains the selected policy shown in the legend. */
  readonly rangeOverride?: { readonly min: number; readonly max: number } | null;
  readonly rasterOpacity: number;
  readonly showColor: boolean;
  readonly showArrows: boolean;
  readonly showContours: boolean;
  readonly showStreamlines?: boolean;
  readonly vectorBudget: number;
  readonly vectorScale: number;
  readonly vectorStyle: {
    readonly color: string;
    readonly colorMode: string;
    readonly lengthMode: string;
    readonly opacity: number;
    readonly thickness: number;
  };
  readonly sampleIdentity: string;
  readonly targetLabel?: string;
  readonly colorbarVisible?: boolean;
  readonly colorbarLayout?: PlanarColorbarLayout;
  readonly colorbarFloatingCorner?: StandaloneColorbarCorner;
  readonly onColorbarLayoutChange?: (next: PlanarColorbarLayout) => void;
  readonly onColorbarHide?: () => void;
  /** Fired after a complete raster or overlay-only frame has reached the canvas. */
  readonly onFrameRendered?: () => void;
  readonly onRangeChange?: (next: PlanarColorRangeUpdate) => void;
  readonly onColormapChange?: (colormap: string) => void;
  readonly fieldOverlayContent?: ReactNode;
  readonly className?: string;
}

function buildPlanarFrame(
  plane: StandalonePlanarPlane,
  sliceCoordinate: number,
): PlanarFrame {
  if (plane === "xz") {
    return {
      origin: [0, sliceCoordinate, 0],
      uAxis: [1, 0, 0],
      vAxis: [0, 0, 1],
      normal: [0, 1, 0],
    };
  }
  if (plane === "yz") {
    return {
      origin: [sliceCoordinate, 0, 0],
      uAxis: [0, 1, 0],
      vAxis: [0, 0, 1],
      normal: [1, 0, 0],
    };
  }
  return {
    origin: [0, 0, sliceCoordinate],
    uAxis: [1, 0, 0],
    vAxis: [0, 1, 0],
    normal: [0, 0, 1],
  };
}

const DEFAULT_INTERACTION: PlanarInteraction = { panU: 0, panV: 0, zoom: 1 };

/**
 * Shared standalone 2D planar field viewer powered by the exact live 2D engine
 * (`PlanarSurface`, Web Worker colorizer, `PlanarAxes`, `PlanarColorLegend`,
 * Marching Squares contours, vector glyphs, and streamlines).
 */
export function StandalonePlanarFieldViewer({
  bounds,
  plane,
  sliceCoordinate = 0,
  resolution,
  scalar,
  mask,
  worldVectors = null,
  quantityId,
  canonicalUnit,
  component,
  colormap,
  rangeMode,
  rangeMin = null,
  rangeMax = null,
  rangeOverride = null,
  rasterOpacity,
  showColor,
  showArrows,
  showContours,
  showStreamlines = false,
  vectorBudget,
  vectorScale,
  vectorStyle,
  sampleIdentity,
  targetLabel,
  colorbarVisible = true,
  colorbarLayout = "docked-right",
  colorbarFloatingCorner = "bottom-right",
  onColorbarLayoutChange,
  onColorbarHide,
  onFrameRendered,
  onRangeChange,
  onColormapChange,
  fieldOverlayContent,
  className,
}: StandalonePlanarFieldViewerProps) {
  const [interactionState, setInteractionState] = useState<{
    readonly plane: StandalonePlanarPlane;
    readonly value: PlanarInteraction;
  }>({ plane, value: DEFAULT_INTERACTION });

  const [floatingOffset, setFloatingOffset] = useState<{
    readonly corner: StandaloneColorbarCorner;
    readonly dx: number;
    readonly dy: number;
  }>({ corner: colorbarFloatingCorner, dx: 0, dy: 0 });
  const dragOriginRef = useRef<{
    readonly startX: number;
    readonly startY: number;
    readonly baseDx: number;
    readonly baseDy: number;
  } | null>(null);

  const activeOffset =
    floatingOffset.corner === colorbarFloatingCorner
      ? { dx: floatingOffset.dx, dy: floatingOffset.dy }
      : { dx: 0, dy: 0 };

  const onDragPointerDown: PointerEventHandler<HTMLElement> = (event) => {
    if (event.button !== 0 || (event.target as HTMLElement).closest("button, input")) return;
    event.currentTarget.setPointerCapture(event.pointerId);
    dragOriginRef.current = {
      startX: event.clientX,
      startY: event.clientY,
      baseDx: activeOffset.dx,
      baseDy: activeOffset.dy,
    };
  };
  const onDragPointerMove: PointerEventHandler<HTMLElement> = (event) => {
    const drag = dragOriginRef.current;
    if (!drag) return;
    setFloatingOffset({
      corner: colorbarFloatingCorner,
      dx: drag.baseDx + (event.clientX - drag.startX),
      dy: drag.baseDy + (event.clientY - drag.startY),
    });
  };
  const onDragPointerEnd: PointerEventHandler<HTMLElement> = () => {
    dragOriginRef.current = null;
  };

  const interaction =
    interactionState.plane === plane ? interactionState.value : DEFAULT_INTERACTION;

  const frame = useMemo(
    () => buildPlanarFrame(plane, sliceCoordinate),
    [plane, sliceCoordinate],
  );

  const projectedVectors = useMemo(() => {
    if (!worldVectors || worldVectors.length < resolution[0] * resolution[1] * 3) {
      return null;
    }
    return projectPlanarVectors(worldVectors, frame);
  }, [frame, resolution, worldVectors]);

  const model = useMemo(() => {
    const normalizedRange =
      resolvePlanarRenderRangePolicy(
        {
          mode: rangeMode,
          min: rangeMin,
          max: rangeMax,
        },
        rangeOverride,
      ) ?? { mode: "auto" as const };
    const hasVectors = Boolean(projectedVectors && worldVectors);
    return buildFieldMapRenderModel({
      bounds,
      canonicalUnit: canonicalUnit || "1",
      colormap,
      component,
      frame,
      interaction,
      layers: {
        raster: showColor,
        vectors: hasVectors && showArrows,
        contours: showContours,
        streamlines: hasVectors && showStreamlines,
        mesh: false,
        probes: true,
      },
      mask,
      range: normalizedRange,
      rasterOpacity,
      resolution,
      sampleIdentity,
      scalar,
      vectors: projectedVectors,
      worldVectors,
      vectorBudget,
      vectorScale,
      vectorStyle: {
        color: vectorStyle.color,
        colorMode: vectorStyle.colorMode,
        lengthMode: vectorStyle.lengthMode,
        opacity: vectorStyle.opacity,
        thickness: vectorStyle.thickness,
      },
    });
  }, [
    bounds,
    canonicalUnit,
    colormap,
    component,
    frame,
    interaction,
    mask,
    projectedVectors,
    rangeMax,
    rangeMin,
    rangeMode,
    rangeOverride,
    rasterOpacity,
    resolution,
    sampleIdentity,
    scalar,
    showArrows,
    showColor,
    showContours,
    showStreamlines,
    vectorBudget,
    vectorScale,
    vectorStyle.color,
    vectorStyle.colorMode,
    vectorStyle.lengthMode,
    vectorStyle.opacity,
    vectorStyle.thickness,
    worldVectors,
  ]);

  const legendNode = colorbarVisible ? (
    <PlanarColorLegend
      colormap={model.colormap}
      compact
      component={component}
      dragHandleProps={
        colorbarLayout === "floating"
          ? {
              onPointerDown: onDragPointerDown,
              onPointerMove: onDragPointerMove,
              onPointerUp: onDragPointerEnd,
              onPointerCancel: onDragPointerEnd,
            }
          : undefined
      }
      layout={colorbarLayout}
      legendUnit={model.display.legendUnit}
      probeScale={model.display.probeScale}
      quantityId={quantityId}
      range={model.range}
      rangeMode={rangeMode}
      targetLabel={targetLabel}
      onColormapChange={onColormapChange}
      onHide={onColorbarHide}
      onLayoutChange={onColorbarLayoutChange}
      onRangeChange={onRangeChange}
    />
  ) : null;

  const isDockedRight = colorbarVisible && colorbarLayout === "docked-right";
  const isDockedBottom = colorbarVisible && colorbarLayout === "docked-bottom";
  const isFloating = colorbarVisible && colorbarLayout === "floating";

  return (
    <div
      className={cn(
        "fm-field-map fm-field-map--embedded",
        isDockedRight && "fm-field-map--colorbar-docked-right",
        isDockedBottom && "fm-field-map--colorbar-docked-bottom",
        className,
      )}
      data-colorbar-layout={colorbarVisible ? colorbarLayout : "hidden"}
      data-live-planar-engine="true"
    >
      <div className="fm-field-map__stage">
        <PlanarSurface
          fieldOverlayContent={fieldOverlayContent}
          model={model}
          onRenderEvidence={onFrameRendered}
          onInteraction={(next) => setInteractionState({ plane, value: next })}
        />
        {isFloating ? (
          <div
            className={cn(
              "fm-field-map__single-legend",
              `fm-field-map__single-legend--${colorbarFloatingCorner}`,
            )}
            style={
              activeOffset.dx !== 0 || activeOffset.dy !== 0
                ? { transform: `translate3d(${activeOffset.dx}px, ${activeOffset.dy}px, 0)` }
                : undefined
            }
          >
            {legendNode}
          </div>
        ) : null}
      </div>
      {isDockedRight ? (
        <div className="fm-field-map__docked-legend fm-field-map__docked-legend--right">
          {legendNode}
        </div>
      ) : null}
      {isDockedBottom ? (
        <div className="fm-field-map__docked-legend fm-field-map__docked-legend--bottom">
          {legendNode}
        </div>
      ) : null}
    </div>
  );
}

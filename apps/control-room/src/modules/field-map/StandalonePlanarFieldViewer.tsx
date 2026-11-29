"use client";

import { useMemo, useState } from "react";

import { cn } from "@/shared/utils/className";

import {
  PlanarColorLegend,
  type PlanarColorRangeMode,
  type PlanarColorRangeUpdate,
} from "./components/PlanarColorLegend";
import {
  buildFieldMapRenderModel,
  normalizePlanarColorRange,
  projectPlanarVectors,
  type PlanarFrame,
} from "./model/fieldMapRenderModel";
import { PlanarSurface } from "./renderer/PlanarSurface";
import type { PlanarInteraction } from "./renderer/planarInteraction";

export type StandalonePlanarPlane = "xy" | "xz" | "yz";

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
  readonly onRangeChange?: (next: PlanarColorRangeUpdate) => void;
  readonly onColormapChange?: (colormap: string) => void;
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
  onRangeChange,
  onColormapChange,
  className,
}: StandalonePlanarFieldViewerProps) {
  const [interactionState, setInteractionState] = useState<{
    readonly plane: StandalonePlanarPlane;
    readonly value: PlanarInteraction;
  }>({ plane, value: DEFAULT_INTERACTION });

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
      normalizePlanarColorRange({
        mode: rangeMode,
        min: rangeMin,
        max: rangeMax,
      }) ?? { mode: "auto" as const };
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

  return (
    <div
      className={cn("fm-field-map fm-field-map--embedded", className)}
      data-live-planar-engine="true"
    >
      <div className="fm-field-map__stage">
        <PlanarSurface
          model={model}
          onInteraction={(next) => setInteractionState({ plane, value: next })}
        />
        <div className="fm-field-map__single-legend">
          <PlanarColorLegend
            colormap={model.colormap}
            compact
            component={component}
            legendUnit={model.display.legendUnit}
            probeScale={model.display.probeScale}
            quantityId={quantityId}
            range={model.range}
            rangeMode={rangeMode}
            targetLabel={targetLabel}
            onColormapChange={onColormapChange}
            onRangeChange={onRangeChange}
          />
        </div>
      </div>
    </div>
  );
}

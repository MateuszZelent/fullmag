"use client";

import { useState } from "react";
import { Box, ChevronLeft, ChevronRight, Crop, X } from "lucide-react";

import type {
  DomainMetaResource,
  PlanarFieldMetaResource,
  VisualizationStateResource,
} from "@/kernel/api/apiTypes";
import {
  formatSectionLength,
  fullThicknessSlabOperator,
  matchObjectLayer,
  objectLayerSlice,
  resolvePlanarSectionGeometryFromMeta,
  resolvedSectionCoordinate,
  sectionLayerCount,
  sectionLayerFraction,
  sectionLayerIndex,
  sectionReduction,
  sectionStopPosition,
  type ObjectSectionLayer,
  type PlanarSectionPlane,
} from "@/kernel/visualization/planarSectionModel";
import {
  usePlanarCursorUv,
  type PlanarCursorUv,
  type PlanarUvRect,
} from "@/kernel/visualization/planarToolStore";
import { Button } from "@/shared/ui/Button";
import { Separator } from "@/shared/ui/Separator";
import { Slider } from "@/shared/ui/Slider";

type PlanarSectionResource = NonNullable<PlanarFieldMetaResource["section"]>;
type DefaultOperator = NonNullable<VisualizationStateResource["planar"]>["default_slice"]["operator"];

/** Steps of the continuous position slider (unstructured sections). */
const FRACTION_STEPS = 1000;

export interface PlanarStatusBarProps {
  /** Plane of the Default source; null for a monitor source (no slider). */
  planeLabel: "XY" | "XZ" | "YZ" | null;
  section: PlanarSectionResource | null;
  /** Optional FDM domain metadata to derive cell size `dx×dy` for the scrubber. */
  domain?: DomainMetaResource | null;
  positionFraction: number;
  /** Called once when a slider drag or key press is released. */
  onPositionCommit(fraction: number): void;
  onStep(direction: -1 | 1): void;
  /** Switches FDM slice reduction (`Single | Slab Avg | Object slab`). */
  onOperatorChange?: (operator: DefaultOperator, positionFraction?: number) => void;
  /** Active PlanarMonitor identifier when `planeLabel` is null. */
  monitorId?: string | null;
  onShowMonitorIn3D?: () => void;
  zoom: number;
  crop: PlanarUvRect | null;
  onClearCrop(): void;
  /** Default-slice operator; an average shows its extent instead of a slider. */
  operator?: DefaultOperator;
  /** Realized objects along the normal; a matching slab is named in the caption. */
  objectLayers?: readonly ObjectSectionLayer[];
  /** Normal coordinate of the frame on screen (may lag a new request). */
  shownCoordinateM?: number | null;
  /** Formats the cursor position in the plane's world axes. */
  formatCursor?: (cursor: PlanarCursorUv) => string;
  /** 0 ms live cursor value readout from decoded local raster (`localProbe`). */
  sampleCursorValue?: (cursor: PlanarCursorUv) => string | null;
  /** Formats the crop window in the plane's world axes. */
  formatCrop?: (crop: PlanarUvRect) => string;
}

function defaultCursorLabel(cursor: PlanarCursorUv): string {
  return `u ${formatSectionLength(cursor.u_m)} · v ${formatSectionLength(cursor.v_m)}`;
}

function cropLabel(crop: PlanarUvRect): string {
  return `u ${formatSectionLength(crop.u_min_m)}…${formatSectionLength(crop.u_max_m)} · v ${formatSectionLength(crop.v_min_m)}…${formatSectionLength(crop.v_max_m)}`;
}

/**
 * Floating bottom glass slice scrubber & 0 ms live cursor telemetry dock (2D-01, 2D-11).
 * Adapts smoothly between FDM discrete cell layers (`Single | Slab Avg | Object slab`
 * + `dx×dy`) and FEM continuous/swept cuts (`cut_element_count` / `node plane`).
 */
export function PlanarStatusBar({
  planeLabel,
  section,
  domain = null,
  positionFraction,
  onPositionCommit,
  onStep,
  onOperatorChange,
  monitorId = null,
  onShowMonitorIn3D,
  zoom,
  crop,
  onClearCrop,
  operator = { kind: "plane_sample" },
  objectLayers = [],
  shownCoordinateM = null,
  formatCursor = defaultCursorLabel,
  sampleCursorValue,
  formatCrop = cropLabel,
}: PlanarStatusBarProps) {
  const cursor = usePlanarCursorUv();
  const plane = planeLabel ? (planeLabel.toLowerCase() as PlanarSectionPlane) : null;
  const geometry = plane ? resolvePlanarSectionGeometryFromMeta(section, plane, domain) : null;
  const reduction = sectionReduction(operator, geometry);
  const objectLayer = plane
    ? matchObjectLayer({ operator, position_fraction: positionFraction }, geometry, objectLayers)
    : null;
  const layerCount = sectionLayerCount(geometry);
  const isFdmCellLayers = geometry !== null && geometry.layerCount !== null && !geometry.stops;
  const layerNoun = geometry?.stops ? "node plane" : "layer";
  const [draft, setDraft] = useState<{ key: string; value: number } | null>(null);
  const draftKey = `${plane ?? "monitor"}:${layerCount ?? "continuous"}`;
  const committedStep = layerCount !== null && geometry
    ? sectionLayerIndex(geometry, positionFraction) ?? 0
    : Math.round(positionFraction * FRACTION_STEPS);
  const drafting = draft?.key === draftKey;
  const step = drafting ? draft.value : committedStep;
  const stepFraction = (value: number) => layerCount !== null && geometry
    ? sectionLayerFraction(geometry, value)
    : value / FRACTION_STEPS;
  const betweenStops = !drafting && geometry?.stops
    ? !sectionStopPosition(geometry, positionFraction).onStop
    : false;
  const cutElements = layerCount === null && section?.plane === plane
    ? section?.cut_element_count ?? null
    : null;
  const fraction = drafting ? stepFraction(step) : positionFraction;
  const coordinate = geometry ? resolvedSectionCoordinate(geometry, fraction) : null;
  const axis = geometry?.normal ?? (plane === "xy" ? "z" : plane === "xz" ? "y" : "x");
  const pendingCoordinate = geometry !== null &&
    coordinate !== null &&
    shownCoordinateM !== null &&
    Number.isFinite(shownCoordinateM) &&
    Math.abs(shownCoordinateM - coordinate) > 1e-6 * geometry.normalExtent;

  const commit = (value: number) => {
    setDraft(null);
    if (value === committedStep) return;
    onPositionCommit(stepFraction(value));
  };
  const stepBy = (direction: -1 | 1) => {
    setDraft(null);
    onStep(direction);
  };

  const cellSpacingCaption = isFdmCellLayers && geometry?.cellSpacing
    ? `${formatSectionLength(geometry.cellSpacing[0])}×${formatSectionLength(geometry.cellSpacing[1])}`
    : null;

  const caption = (() => {
    if (reduction === "average") {
      return `Mean over ${axis.toUpperCase()}${layerCount !== null ? ` · ${layerCount} layers` : ""}`;
    }
    if (objectLayer && !drafting) {
      return `${objectLayer.name} · ${axis} ∈ [${formatSectionLength(objectLayer.min)}, ${formatSectionLength(objectLayer.max)}] · slab`;
    }
    const prefix = pendingCoordinate
      ? `showing ${axis} = ${formatSectionLength(shownCoordinateM ?? Number.NaN)} · loading `
      : `${axis}: `;
    const suffix = layerCount === null
      ? cutElements !== null && !pendingCoordinate
        ? ` · ${cutElements.toLocaleString("en-US")} el.`
        : ""
      : betweenStops
        ? ` · between ${layerNoun}s`
        : ` · ${layerNoun} ${step} / ${layerCount - 1}`;
    return `${prefix}${formatSectionLength(coordinate ?? Number.NaN)}${suffix}`;
  })();

  const liveValue = cursor && sampleCursorValue ? sampleCursorValue(cursor) : null;
  const activeFdmMode = reduction === "average"
    ? "average"
    : objectLayer !== null
      ? "object"
      : "single";

  const cycleObjectSlab = () => {
    if (!onOperatorChange || !geometry || objectLayers.length === 0) return;
    const currentIndex = objectLayer
      ? objectLayers.findIndex((entry) => entry.objectId === objectLayer.objectId)
      : -1;
    const nextLayer = objectLayers[(currentIndex + 1) % objectLayers.length]!;
    const slice = objectLayerSlice(geometry, nextLayer);
    onOperatorChange(slice.operator, slice.position_fraction);
  };

  return (
    <div aria-label="2D view status" className="fm-planar-statusbar" role="group">
      <div className="fm-planar-statusbar__slice-group">
        <span className="fm-planar-statusbar__plane">
          {planeLabel ?? (monitorId ? `Monitor · ${monitorId}` : "Monitor")}
        </span>
        {!plane && onShowMonitorIn3D ? (
          <Button
            aria-label="Show monitor in 3D"
            className="fm-planar-statusbar__mini-btn"
            size="sm"
            type="button"
            variant="ghost"
            onClick={onShowMonitorIn3D}
          >
            <Box aria-hidden="true" size={12} />
            <span>Show in 3D</span>
          </Button>
        ) : null}
        {plane && reduction !== "average" ? (
          <div className="fm-planar-statusbar__section">
            <Button
              aria-keyshortcuts="["
              aria-label={layerCount !== null ? "Previous layer" : "Move section back"}
              className="fm-planar-statusbar__step-btn"
              disabled={geometry === null}
              size="icon"
              type="button"
              variant="ghost"
              onClick={() => stepBy(-1)}
            >
              <ChevronLeft aria-hidden="true" size={14} />
            </Button>
            <Slider
              aria-label={layerCount !== null ? `Layer along ${axis}` : `Position along ${axis}`}
              className="fm-planar-statusbar__slider"
              disabled={geometry === null || (layerCount !== null && layerCount < 2)}
              max={layerCount !== null ? Math.max(layerCount - 1, 0) : FRACTION_STEPS}
              min={0}
              step={1}
              value={[step]}
              valueText={(value) => {
                const at = geometry ? resolvedSectionCoordinate(geometry, stepFraction(value)) : null;
                const where = `${axis} = ${formatSectionLength(at ?? Number.NaN)}`;
                return layerCount !== null ? `${layerNoun} ${value} of ${layerCount - 1}, ${where}` : where;
              }}
              onValueChange={(values) => {
                const value = values[0];
                if (value !== undefined) setDraft({ key: draftKey, value });
              }}
              onValueCommit={(values) => {
                const value = values[0];
                if (value !== undefined) commit(value);
              }}
            />
            <Button
              aria-keyshortcuts="]"
              aria-label={layerCount !== null ? "Next layer" : "Move section forward"}
              className="fm-planar-statusbar__step-btn"
              disabled={geometry === null}
              size="icon"
              type="button"
              variant="ghost"
              onClick={() => stepBy(1)}
            >
              <ChevronRight aria-hidden="true" size={14} />
            </Button>
          </div>
        ) : null}
        {plane ? (
          <span
            aria-live="polite"
            className="fm-planar-statusbar__caption"
            title={cutElements !== null && geometry?.navigationStepM
              ? `‹ › step ${formatSectionLength(geometry.navigationStepM)}: median height of the cut elements (navigation aid, not a data layer)`
              : undefined}
          >
            {caption}
          </span>
        ) : null}
        {cellSpacingCaption ? (
          <span className="fm-planar-statusbar__cell-size" title="FDM in-plane cell size (dx × dy)">
            {cellSpacingCaption}
          </span>
        ) : null}
        {plane && isFdmCellLayers && geometry && onOperatorChange ? (
          <div aria-label="FDM slice mode" className="fm-planar-statusbar__mode-seg" role="group">
            <button
              aria-pressed={activeFdmMode === "single"}
              className="fm-planar-statusbar__mode-btn"
              type="button"
              onClick={() => onOperatorChange({ kind: "plane_sample" })}
            >
              Single
            </button>
            <button
              aria-pressed={activeFdmMode === "average"}
              className="fm-planar-statusbar__mode-btn"
              type="button"
              onClick={() => onOperatorChange(fullThicknessSlabOperator(geometry))}
            >
              Slab Avg
            </button>
            {objectLayers.length > 0 ? (
              <button
                aria-pressed={activeFdmMode === "object"}
                className="fm-planar-statusbar__mode-btn"
                title={objectLayer
                  ? `Showing ${objectLayer.name} slab (click to cycle object slabs)`
                  : `Average over ${objectLayers[0]!.name}`}
                type="button"
                onClick={cycleObjectSlab}
              >
                {objectLayer ? objectLayer.name : "Object slab"}
              </button>
            ) : null}
          </div>
        ) : null}
      </div>

      <Separator className="fm-planar-statusbar__separator" orientation="vertical" />

      <div className="fm-planar-statusbar__telemetry">
        <output aria-label="Cursor position" className="fm-planar-statusbar__cursor">
          {cursor ? formatCursor(cursor) : "—"}
        </output>
        {liveValue ? (
          <output aria-label="Cursor field value" className="fm-planar-statusbar__value" data-planar-live-value="">
            {liveValue}
          </output>
        ) : null}
        <output aria-label="Zoom" className="fm-planar-statusbar__zoom">
          {`${Math.round(zoom * 100)}%`}
        </output>
        {crop ? (
          <span className="fm-planar-statusbar__crop" data-planar-crop="">
            <Crop aria-hidden="true" size={12} />
            <span>{formatCrop(crop)}</span>
            <Button
              aria-label="Clear crop"
              size="icon"
              type="button"
              variant="ghost"
              onClick={onClearCrop}
            >
              <X aria-hidden="true" size={12} />
            </Button>
          </span>
        ) : null}
      </div>
    </div>
  );
}

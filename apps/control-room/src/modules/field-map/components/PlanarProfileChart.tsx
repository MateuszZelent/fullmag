"use client";

import { useEffect, useMemo, useRef, useState, type PointerEvent as ReactPointerEvent } from "react";

import type { PlanarFieldProfileResource } from "@/kernel/api/apiTypes";
import { ChartExportControls } from "@/shared/analysis-charts/ChartExportControls";
import { EChartsCanvasSurface } from "@/shared/analysis-charts/EChartsCanvasSurface";
import type { ChartRendererOwner } from "@/shared/analysis-charts/chartRenderer";
import { formatValueWithUnit } from "@/shared/domain/physics/displayUnits";
import { Button } from "@/shared/ui/Button";

import {
  fieldMapDisplayStore,
  useFieldMapProfileCursorFraction,
} from "../model/fieldMapDisplayStore";
import {
  planarProfileChartModel,
  planarProfileElementFaceCrossings,
  sampleProfileAtFraction,
  type PlanarProfileDisplay,
} from "./PlanarProfileChart.model";

const DEFAULT_DRAWER_HEIGHT_PX = 204;
const MIN_DRAWER_HEIGHT_PX = 148;
const MAX_DRAWER_HEIGHT_PX = 460;
/** Standard horizontal ECharts plot padding for syncing pointer x -> arc fraction. */
const PLOT_INSET_LEFT_PX = 58;
const PLOT_INSET_RIGHT_PX = 24;

export function PlanarProfileChart({
  display,
  onClear,
  onSnapDirection,
  profile,
  quantityLabel,
  status,
}: {
  display: PlanarProfileDisplay;
  onClear: () => void;
  onSnapDirection?: (direction: "horizontal" | "vertical") => void;
  profile: PlanarFieldProfileResource | null;
  quantityLabel: string;
  status: string;
}) {
  const exportRef = useRef<ChartRendererOwner | null>(null);
  const bodyRef = useRef<HTMLDivElement | null>(null);
  const [heightPx, setHeightPx] = useState(DEFAULT_DRAWER_HEIGHT_PX);
  const resizeRef = useRef<{ pointerId: number; startY: number; startHeight: number } | null>(null);
  const cursorFraction = useFieldMapProfileCursorFraction();

  useEffect(() => () => fieldMapDisplayStore.setProfileCursorFraction(null), []);

  const model = useMemo(
    () => (profile ? planarProfileChartModel(profile, display, quantityLabel) : null),
    [display, profile, quantityLabel],
  );
  const faceCrossings = useMemo(
    () => (profile ? planarProfileElementFaceCrossings(profile, display) : []),
    [display, profile],
  );
  const cursorSample = useMemo(
    () => (profile && cursorFraction !== null ? sampleProfileAtFraction(profile, cursorFraction, display) : null),
    [cursorFraction, display, profile],
  );

  const onResizeDown = (event: ReactPointerEvent<HTMLDivElement>) => {
    event.preventDefault();
    resizeRef.current = {
      pointerId: event.pointerId,
      startHeight: heightPx,
      startY: event.clientY,
    };
    event.currentTarget.setPointerCapture?.(event.pointerId);
  };

  const onResizeMove = (event: ReactPointerEvent<HTMLDivElement>) => {
    const active = resizeRef.current;
    if (!active || active.pointerId !== event.pointerId) return;
    const delta = active.startY - event.clientY;
    setHeightPx(Math.min(MAX_DRAWER_HEIGHT_PX, Math.max(MIN_DRAWER_HEIGHT_PX, active.startHeight + delta)));
  };

  const onResizeUp = (event: ReactPointerEvent<HTMLDivElement>) => {
    if (resizeRef.current?.pointerId !== event.pointerId) return;
    resizeRef.current = null;
    if (event.currentTarget.hasPointerCapture?.(event.pointerId)) {
      event.currentTarget.releasePointerCapture(event.pointerId);
    }
  };

  const onPlotPointerMove = (event: ReactPointerEvent<HTMLDivElement>) => {
    const rect = bodyRef.current?.getBoundingClientRect();
    if (!rect || rect.width <= PLOT_INSET_LEFT_PX + PLOT_INSET_RIGHT_PX) return;
    const innerWidth = rect.width - PLOT_INSET_LEFT_PX - PLOT_INSET_RIGHT_PX;
    const raw = (event.clientX - rect.left - PLOT_INSET_LEFT_PX) / innerWidth;
    if (raw < -0.02 || raw > 1.02) {
      fieldMapDisplayStore.setProfileCursorFraction(null);
      return;
    }
    fieldMapDisplayStore.setProfileCursorFraction(Math.min(1, Math.max(0, raw)));
  };

  const onPlotPointerLeave = () => {
    fieldMapDisplayStore.setProfileCursorFraction(null);
  };

  return (
    <section
      aria-label="Line profile"
      className="fm-field-map__profile"
      style={{ height: `${heightPx}px` }}
    >
      <div
        aria-label="Resize line profile drawer"
        aria-orientation="horizontal"
        aria-valuemax={MAX_DRAWER_HEIGHT_PX}
        aria-valuemin={MIN_DRAWER_HEIGHT_PX}
        aria-valuenow={heightPx}
        className="fm-field-map__profile-resizer"
        role="separator"
        tabIndex={0}
        title="Drag to resize profile drawer"
        onKeyDown={(event) => {
          if (event.key === "ArrowUp") {
            event.preventDefault();
            setHeightPx((prev) => Math.min(MAX_DRAWER_HEIGHT_PX, prev + 24));
          } else if (event.key === "ArrowDown") {
            event.preventDefault();
            setHeightPx((prev) => Math.max(MIN_DRAWER_HEIGHT_PX, prev - 24));
          }
        }}
        onPointerCancel={onResizeUp}
        onPointerDown={onResizeDown}
        onPointerMove={onResizeMove}
        onPointerUp={onResizeUp}
      />
      <div className="fm-field-map__profile-header">
        <div className="fm-field-map__profile-summary">
          <span aria-hidden="true" className="fm-field-map__profile-dot" />
          <strong className="fm-field-map__profile-title">Line-Cut Profile</strong>
          <span className="fm-field-map__profile-meta">
            {profile
              ? `${quantityLabel} · L = ${formatValueWithUnit(profile.length_m * display.lengthScale, display.lengthUnit)} · ${profile.points.length} pts`
              : status}
          </span>
          {faceCrossings.length > 0 ? (
            <span className="fm-field-map__profile-fem-badge" data-planar-profile-faces={faceCrossings.length}>
              {`${faceCrossings.length} FEM element faces`}
            </span>
          ) : null}
        </div>
        <div className="fm-field-map__profile-actions">
          <span aria-live="polite" className="fm-field-map__profile-cursor-readout">
            {cursorSample
              ? `s = ${formatValueWithUnit(cursorSample.sDisplay, display.lengthUnit)}${
                  cursorSample.scalarDisplay !== null
                    ? ` · ${formatValueWithUnit(cursorSample.scalarDisplay, display.legendUnit)}`
                    : ""
                }${cursorSample.isElementFace ? " (face)" : ""}`
              : "Hover curve to sync map cursor"}
          </span>
          {onSnapDirection ? (
            <>
              <Button
                className="fm-field-map__profile-btn"
                size="sm"
                title="Snap horizontal cut through centre"
                type="button"
                variant="ghost"
                onClick={() => onSnapDirection("horizontal")}
              >
                H-cut
              </Button>
              <Button
                className="fm-field-map__profile-btn"
                size="sm"
                title="Snap vertical cut through centre"
                type="button"
                variant="ghost"
                onClick={() => onSnapDirection("vertical")}
              >
                V-cut
              </Button>
            </>
          ) : null}
          {model && model.status === "ready" ? (
            <ChartExportControls model={model} rendererRef={exportRef} />
          ) : null}
          <Button className="fm-field-map__profile-btn" size="sm" type="button" variant="ghost" onClick={onClear}>
            Clear (Esc)
          </Button>
        </div>
      </div>
      <div
        className="fm-field-map__profile-body"
        ref={bodyRef}
        onPointerLeave={onPlotPointerLeave}
        onPointerMove={onPlotPointerMove}
      >
        {model && model.status === "ready" ? (
          <>
            <EChartsCanvasSurface
              className="fm-field-map__profile-chart"
              exportRef={exportRef}
              model={model}
            />
            {cursorFraction !== null ? (
              <span
                aria-hidden="true"
                className="fm-field-map__profile-sync-line"
                style={{
                  left: `calc(${PLOT_INSET_LEFT_PX}px + ${cursorFraction} * (100% - ${PLOT_INSET_LEFT_PX + PLOT_INSET_RIGHT_PX}px))`,
                }}
              />
            ) : null}
            {faceCrossings.length > 0 ? (
              <div
                aria-label="FEM element face crossings"
                className="fm-field-map__profile-face-rail"
                style={{ left: `${PLOT_INSET_LEFT_PX}px`, right: `${PLOT_INSET_RIGHT_PX}px` }}
              >
                {faceCrossings.slice(0, 128).map((crossing, index) => (
                  <span
                    className="fm-field-map__profile-face-tick"
                    key={`${crossing.fraction}:${index}`}
                    style={{ left: `${crossing.fraction * 100}%` }}
                    title={`FEM element face at s = ${formatValueWithUnit(crossing.sDisplay, display.lengthUnit)}`}
                  />
                ))}
              </div>
            ) : null}
          </>
        ) : model ? (
          <p className="fm-field-map__profile-empty" role="status">{model.statusMessage}</p>
        ) : null}
      </div>
    </section>
  );
}

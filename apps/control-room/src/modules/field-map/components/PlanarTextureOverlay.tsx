"use client";

import { useMemo, type JSX } from "react";

import {
  sectionUvToScreenPx,
  compactTextureLabel,
  selectNonOverlappingLabelIndices,
  type TextureOverlayModel,
} from "@/shared/domain/analysis/textureOverlay";

export interface PlanarTextureOverlayProps {
  readonly model: TextureOverlayModel;
  /** Displayed physical viewport `[uMin, uMax, vMin, vMax]` in metres (`PlanarSurface.model.viewport`). */
  readonly viewportBoundsUvM: readonly [number, number, number, number];
  /** Virtual pixel budget used for collision-free label culling (default 480x480). */
  readonly labelRefSizePx?: { readonly width: number; readonly height: number };
  readonly showLegend?: boolean;
  readonly onSelectTrack?: (trackId: string, additive: boolean) => void;
}

function toPct(
  uM: number,
  vM: number,
  viewport: readonly [number, number, number, number],
  crop?: readonly [number, number, number, number] | null,
): { readonly xPct: number; readonly yPct: number; readonly clipped: boolean } {
  const proj = sectionUvToScreenPx(uM, vM, viewport, { width: 100, height: 100 }, crop);
  return { xPct: proj.xPx, yPct: proj.yPx, clipped: proj.clippedByCrop };
}

function polarityStrokeVar(polarity: -1 | 0 | 1 | null, selected: boolean): string {
  if (selected) return "var(--fm-analyze-accent)";
  if (polarity === 1) return "var(--fm-accent)";
  if (polarity === -1) return "var(--fm-danger)";
  return "var(--fm-text-secondary)";
}

/**
 * Only selectable core markers receive pointer and keyboard events. The
 * remaining geometry shares the field's crop and forwards gestures to the map.
 */
export function PlanarTextureOverlay({
  model,
  viewportBoundsUvM,
  labelRefSizePx = { width: 480, height: 480 },
  showLegend = true,
  onSelectTrack,
}: PlanarTextureOverlayProps): JSX.Element {
  const crop = model.support.cropBoundsUvM;
  const spanU = Math.max(1e-30, Math.abs(viewportBoundsUvM[1] - viewportBoundsUvM[0]));
  const spanV = Math.max(1e-30, Math.abs(viewportBoundsUvM[3] - viewportBoundsUvM[2]));

  const labelSet = useMemo(
    () => selectNonOverlappingLabelIndices(model.markers, viewportBoundsUvM, labelRefSizePx, 40),
    [labelRefSizePx, model.markers, viewportBoundsUvM],
  );

  return (
    <div
      className="fm-planar-texture-overlay"
      data-has-gap-breaks={String(model.hasGapBreaks)}
      data-has-pbc-breaks={String(model.hasPbcBreaks)}
      data-marker-count={String(model.markers.length)}
      data-overlay-id={model.overlayId}
      data-segment-count={String(model.trackSegments.length)}
      style={{
        inset: 0,
        overflow: "hidden",
        pointerEvents: "none",
        position: "absolute",
      }}
    >
      <svg
        aria-label="Magnetic texture tracks and contours"
        preserveAspectRatio="none"
        style={{ height: "100%", width: "100%" }}
        viewBox="0 0 100 100"
      >
        {/* Reference rings (r_core, R_max) */}
        {model.referenceRings.map((ring, idx) => {
          const c = toPct(ring.centerUvM[0], ring.centerUvM[1], viewportBoundsUvM, crop);
          const rx = Math.max(0.4, (ring.radiusM / spanU) * 100);
          const ry = Math.max(0.4, (ring.radiusM / spanV) * 100);
          return (
            <ellipse
              cx={c.xPct}
              cy={c.yPct}
              data-texture-ring={ring.kind}
              fill="none"
              key={`ring-${ring.kind}-${idx}`}
              rx={rx}
              ry={ry}
              stroke="var(--fm-border-control)"
              strokeDasharray="4 3"
              strokeWidth={1.25}
              vectorEffect="non-scaling-stroke"
            />
          );
        })}

        {/* Dynamic / static m_z(r, tau) = 0 contour segments */}
        {model.contourSegmentsUvM.map((seg, idx) => {
          const p0 = toPct(seg.a[0], seg.a[1], viewportBoundsUvM, crop);
          const p1 = toPct(seg.b[0], seg.b[1], viewportBoundsUvM, crop);
          return (
            <line
              data-texture-contour=""
              key={`contour-${idx}`}
              stroke="var(--fm-chart-teal)"
              strokeDasharray="3 2"
              strokeWidth={1.35}
              vectorEffect="non-scaling-stroke"
              x1={p0.xPct}
              x2={p1.xPct}
              y1={p0.yPct}
              y2={p1.yPct}
            />
          );
        })}

        {/* Harmonic core orbit R_c(tau) */}
        {model.orbitCurveUvM.length >= 2 ? (
          <polyline
            data-texture-orbit=""
            fill="none"
            points={model.orbitCurveUvM
              .map(([u, v]) => {
                const p = toPct(u, v, viewportBoundsUvM, crop);
                return `${p.xPct.toFixed(4)},${p.yPct.toFixed(4)}`;
              })
              .join(" ")}
            stroke="var(--fm-analyze-accent)"
            strokeWidth={1.6}
            vectorEffect="non-scaling-stroke"
          />
        ) : null}

        {/* Disjoint PBC-safe & gap-safe track polylines */}
        {model.trackSegments.map((seg) => {
          if (seg.pointsUvM.length < 2) return null;
          const pts = seg.pointsUvM
            .map(([u, v]) => {
              const p = toPct(u, v, viewportBoundsUvM, crop);
              return `${p.xPct.toFixed(4)},${p.yPct.toFixed(4)}`;
            })
            .join(" ");
          return (
            <polyline
              data-texture-segment={seg.segmentId}
              data-track-id={seg.trackId}
              fill="none"
              key={`${seg.trackId}:${seg.segmentId}:${pts.slice(0, 32)}`}
              points={pts}
              stroke={polarityStrokeVar(seg.polarity, seg.selected)}
              strokeWidth={seg.selected ? 2.2 : 1.5}
              vectorEffect="non-scaling-stroke"
            />
          );
        })}

        {/* Velocity arrows */}
        {model.markers.map((marker) => {
          if (!marker.velocityUvMS) return null;
          const [vu, vv] = marker.velocityUvMS;
          const speed = Math.hypot(vu, vv);
          if (speed <= 1e-9) return null;
          const p0 = toPct(marker.uvM[0], marker.uvM[1], viewportBoundsUvM, crop);
          if (p0.clipped) return null;
          const arrowLenM = Math.max(marker.radiusM * 2.2, spanU * 0.035);
          const p1 = toPct(
            marker.uvM[0] + (vu / speed) * arrowLenM,
            marker.uvM[1] + (vv / speed) * arrowLenM,
            viewportBoundsUvM,
            crop,
          );
          return (
            <line
              data-texture-velocity={marker.trackId}
              key={`vel-${marker.trackId}`}
              stroke={polarityStrokeVar(marker.polarity, marker.selected)}
              strokeWidth={1.45}
              vectorEffect="non-scaling-stroke"
              x1={p0.xPct}
              x2={p1.xPct}
              y1={p0.yPct}
              y2={p1.yPct}
            />
          );
        })}
      </svg>

      {/* Crisp CSS-positioned core markers with non-color polarity glyphs (+ / × / •) and culled labels */}
      {model.markers.map((marker, idx) => {
        const p = toPct(marker.uvM[0], marker.uvM[1], viewportBoundsUvM, crop);
        if (p.clipped) return null;
        const stroke = polarityStrokeVar(marker.polarity, marker.selected);
        const glyph = marker.polarity === 1 ? "+" : marker.polarity === -1 ? "×" : "•";
        const showLabel = model.showLabels !== false && labelSet.has(idx);

        return (
          <div
            role={onSelectTrack ? "button" : undefined}
            tabIndex={onSelectTrack ? 0 : undefined}
            aria-label={onSelectTrack ? `Select texture ${marker.label}` : undefined}
            aria-pressed={onSelectTrack ? marker.selected : undefined}
            data-texture-u-m={marker.uvM[0]}
            data-texture-v-m={marker.uvM[1]}
            onPointerDown={onSelectTrack ? event => event.stopPropagation() : undefined}
            onClick={onSelectTrack ? event => {
              event.stopPropagation();
              onSelectTrack(marker.trackId, event.shiftKey || event.ctrlKey || event.metaKey);
            } : undefined}
            onKeyDown={onSelectTrack ? event => {
              if (event.key !== "Enter" && event.key !== " ") return;
              event.preventDefault(); event.stopPropagation();
              onSelectTrack(marker.trackId, event.shiftKey || event.ctrlKey || event.metaKey);
            } : undefined}
            data-polarity={String(marker.polarity ?? 0)}
            data-selected={String(marker.selected)}
            title={marker.label}
            data-texture-marker={marker.trackId}
            key={marker.trackId}
            style={{
              alignItems: "center",
              display: "flex",
              gap: "3px",
              left: `${p.xPct}%`,
              position: "absolute",
              pointerEvents:onSelectTrack ? "auto" : undefined,
              cursor:onSelectTrack ? "pointer" : undefined,
              top: `${p.yPct}%`,
              transform: "translate(-8px, -8px)",
            }}
          >
            <span
              aria-hidden="true"
              style={{
                alignItems: "center",
                background: "color-mix(in srgb, var(--fm-bg-overlay) 72%, transparent)",
                border: `${marker.selected ? "2px" : "1.5px"} solid ${stroke}`,
                borderRadius: "var(--fm-radius-pill)",
                color: stroke,
                display: "inline-flex",
                fontFamily: "var(--fm-font-mono)",
                fontSize: "10px",
                fontWeight: 700,
                height: "16px",
                justifyContent: "center",
                lineHeight: 1,
                width: "16px",
              }}
            >
              {glyph}
            </span>
            {showLabel ? (
              <span
                data-texture-label={marker.trackId}
                style={{
                  background: "var(--fm-bg-overlay)",
                  border: `1px solid ${marker.selected ? "var(--fm-analyze-accent)" : "var(--fm-border-default)"}`,
                  borderRadius: "var(--fm-radius-xs)",
                  color: "var(--fm-text-primary)",
                  fontFamily: "var(--fm-font-mono)",
                  fontSize: "10px",
                  lineHeight: 1.2,
                  padding: "1px 4px",
                  whiteSpace: "nowrap",
                }}
              >
                {compactTextureLabel(marker.label)}
              </span>
            ) : null}
          </div>
        );
      })}

      {/* Compact accessible polarity shape+color legend */}
      {showLegend && model.markers.length > 0 ? (
        <div
          data-texture-overlay-legend=""
          style={{
            background: "color-mix(in srgb, var(--fm-bg-overlay) 88%, transparent)",
            border: "1px solid var(--fm-border-subtle)",
            borderRadius: "var(--fm-radius-sm)",
            bottom: "8px",
            color: "var(--fm-text-secondary)",
            display: "inline-flex",
            fontFamily: "var(--fm-font-ui)",
            fontSize: "10px",
            gap: "8px",
            padding: "2px 6px",
            position: "absolute",
            right: "8px",
          }}
        >
          <span>
            <strong style={{ color: "var(--fm-accent)" }}>+</strong> P=+1
          </span>
          <span>
            <strong style={{ color: "var(--fm-danger)" }}>×</strong> P=−1
          </span>
          <span>
            <strong style={{ color: "var(--fm-text-secondary)" }}>•</strong> P=0
          </span>
        </div>
      ) : null}
    </div>
  );
}

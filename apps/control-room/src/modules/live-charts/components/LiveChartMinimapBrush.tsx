"use client";

import { useEffect, useMemo, useRef, type PointerEvent as ReactPointerEvent } from "react";

import { resolveChartTokens } from "@/shared/analysis-charts/fullmagChartTokens";
import type { ChartSeries } from "@/shared/domain/analysis/chartSeries";

import {
  canonicalLiveChartColumnKey,
  formatLiveScientificNumber,
} from "../liveChartsPresentation";
import {
  liveChartsUiStore,
  useLiveChartsUiSelector,
  type LiveChartStageTimelineItem,
} from "../liveChartsUiStore";

export interface LiveChartMinimapBrushProps {
  series: readonly ChartSeries[];
  stages: readonly LiveChartStageTimelineItem[];
  xAxisId: string;
  xUnit: string;
  xExtent: readonly [number, number] | null;
  activeRange: readonly [number, number] | null;
  onRangeChange: (fromSI: number, toSI: number) => void;
}

/**
 * Synchronized X-Axis Overview Minimap Brush.
 * Pure shadcn/ui flat card (`box-shadow: none`, `1px solid var(--fm-border-subtle)`).
 */
export function LiveChartMinimapBrush({
  activeRange,
  onRangeChange,
  series,
  stages,
  xAxisId,
  xExtent,
  xUnit,
}: LiveChartMinimapBrushProps) {
  const brushEnabled = useLiveChartsUiSelector((state) => state.brushEnabled);
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const trackRef = useRef<HTMLDivElement | null>(null);
  const dragRef = useRef<{ spanFrac: number } | null>(null);

  // Pick <m_z> if present, otherwise first non-empty trace for the minimap overview curve.
  const previewSeries = useMemo(() => {
    return (
      series.find((s) => canonicalLiveChartColumnKey(s) === "mz" && s.points.length > 1) ??
      series.find((s) => s.points.length > 1) ??
      null
    );
  }, [series]);

  const { startFrac, endFrac, displayStart, displayEnd } = useMemo(() => {
    if (!xExtent || xExtent[1] <= xExtent[0]) {
      return { startFrac: 0, endFrac: 1, displayStart: null, displayEnd: null };
    }
    const [xMin, xMax] = xExtent;
    const span = xMax - xMin;
    if (!activeRange) {
      return { startFrac: 0, endFrac: 1, displayStart: xMin, displayEnd: xMax };
    }
    const lo = Math.max(xMin, Math.min(xMax, activeRange[0]));
    const hi = Math.max(lo, Math.min(xMax, activeRange[1]));
    return {
      startFrac: (lo - xMin) / span,
      endFrac: (hi - xMin) / span,
      displayStart: lo,
      displayEnd: hi,
    };
  }, [activeRange, xExtent]);

  useEffect(() => {
    if (!brushEnabled) return;
    const canvas = canvasRef.current;
    const track = trackRef.current;
    if (!canvas || !track || !previewSeries || !xExtent) return;
    const [xMin, xMax] = xExtent;
    const xSpan = xMax - xMin;
    if (xSpan <= 0) return;

    const rect = track.getBoundingClientRect();
    const width = Math.max(40, Math.round(rect.width));
    const height = Math.max(18, Math.round(rect.height));
    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    canvas.width = Math.round(width * dpr);
    canvas.height = Math.round(height * dpr);

    const ctx = canvas.getContext("2d");
    if (!ctx) return;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, width, height);

    const tokens = resolveChartTokens(track);
    const strokePrimary = tokens.chartColors.blue;
    const borderStrong = tokens.borderStrong;

    // Subtle stage boundary hairlines (zero colored background washes)
    ctx.strokeStyle = borderStrong;
    ctx.lineWidth = 1;
    for (let i = 1; i < stages.length; i += 1) {
      const stageStart = stages[i]?.xStart;
      if (stageStart === null || stageStart === undefined) continue;
      const sx = ((stageStart - xMin) / xSpan) * width;
      if (sx > 2 && sx < width - 2) {
        ctx.beginPath();
        ctx.moveTo(sx, 0);
        ctx.lineTo(sx, height);
        ctx.stroke();
      }
    }

    let yMin = Number.POSITIVE_INFINITY;
    let yMax = Number.NEGATIVE_INFINITY;
    for (const pt of previewSeries.points) {
      if (!Number.isFinite(pt.y)) continue;
      if (pt.y < yMin) yMin = pt.y;
      if (pt.y > yMax) yMax = pt.y;
    }
    if (!Number.isFinite(yMin) || !Number.isFinite(yMax)) return;
    const ySpan = Math.max(1e-9, yMax - yMin);
    const padY = 2;

    ctx.strokeStyle = strokePrimary;
    ctx.lineWidth = 1.5;
    ctx.lineJoin = "round";
    ctx.beginPath();
    previewSeries.points.forEach((pt, idx) => {
      const px = ((pt.x - xMin) / xSpan) * width;
      const py = padY + ((yMax - pt.y) / ySpan) * (height - padY * 2);
      if (idx === 0) ctx.moveTo(px, py);
      else ctx.lineTo(px, py);
    });
    ctx.stroke();
  }, [brushEnabled, previewSeries, stages, xExtent]);

  if (!brushEnabled || !xExtent) return null;

  const isTime = xAxisId === "t" || xAxisId === "time";
  const formatLabel = (value: number | null) => {
    if (value === null) return "—";
    return isTime
      ? formatLiveScientificNumber(value, xUnit || "s")
      : Math.round(value).toLocaleString();
  };

  const applyCenterFrac = (frac: number, spanFrac: number) => {
    const [xMin, xMax] = xExtent;
    const total = xMax - xMin;
    if (total <= 0) return;
    const clampedSpan = Math.max(0.05, Math.min(1, spanFrac));
    const lo = Math.max(0, Math.min(1 - clampedSpan, frac - clampedSpan / 2));
    const hi = lo + clampedSpan;
    const fromSI = xMin + lo * total;
    const toSI = xMin + hi * total;
    liveChartsUiStore.setXDomain([fromSI, toSI]);
    onRangeChange(fromSI, toSI);
  };

  const handlePointerDown = (event: ReactPointerEvent<HTMLDivElement>) => {
    const track = trackRef.current;
    if (!track) return;
    const rect = track.getBoundingClientRect();
    if (rect.width <= 0) return;
    const f = Math.max(0, Math.min(1, (event.clientX - rect.left) / rect.width));
    const currentSpan = endFrac - startFrac;
    const spanFrac = currentSpan > 0.94 ? 0.45 : currentSpan;
    dragRef.current = { spanFrac };
    track.setPointerCapture(event.pointerId);
    applyCenterFrac(f, spanFrac);
  };

  const handlePointerMove = (event: ReactPointerEvent<HTMLDivElement>) => {
    if (!dragRef.current || !trackRef.current) return;
    const rect = trackRef.current.getBoundingClientRect();
    if (rect.width <= 0) return;
    const f = Math.max(0, Math.min(1, (event.clientX - rect.left) / rect.width));
    applyCenterFrac(f, dragRef.current.spanFrac);
  };

  const handlePointerUp = () => {
    dragRef.current = null;
  };

  return (
    <div
      aria-label="Synchronized X-axis overview brush"
      className="fm-lc-brush-bar tabular-nums"
      role="group"
    >
      <span className="fm-lc-brush-bar__bound">{formatLabel(displayStart)}</span>
      <div
        ref={trackRef}
        className="fm-lc-brush-bar__track"
        title="Drag to pan or zoom time window across all synchronized panes"
        onPointerDown={handlePointerDown}
        onPointerMove={handlePointerMove}
        onPointerUp={handlePointerUp}
      >
        <canvas ref={canvasRef} aria-hidden="true" className="fm-lc-brush-bar__canvas" />
        <div
          className="fm-lc-brush-bar__window"
          style={{
            left: `${startFrac * 100}%`,
            width: `${Math.max(4, (endFrac - startFrac) * 100)}%`,
          }}
        />
      </div>
      <span className="fm-lc-brush-bar__bound">{formatLabel(displayEnd)}</span>
    </div>
  );
}

"use client";

import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type JSX,
  type KeyboardEvent,
  type PointerEvent,
} from "react";
import type { EChartsOption } from "echarts";
import { Maximize2, RotateCcw, ZoomIn, ZoomOut } from "lucide-react";

import { useAnalysisContextSelector, useAnalysisContextStore } from "@/kernel/analysis";
import {
  resolveScientificChartPalette,
  ScientificEChart,
  type ResolvedChartThemePalette,
  type ScientificEChartPointSelectParams,
} from "@/shared/charts/ScientificEChart";
import { useThemeRevision } from "@/shared/charts/useThemeRevision";
import type { DispersionPathKind } from "@/shared/domain/analysis/magnonicsPhysics";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";
import { Slider } from "@/shared/ui/Slider";
import {
  computeNiceTicks,
  computeSkfSignalFitRange,
  evaluateAnalyticOverlayCurvesForSkf,
  extractFilteredSkfRidgePoints,
  formatScientificNumber,
  fullSkfHeatmapRange,
  handleDispersionPointPick,
  isSkfRangeZoomed,
  panSkfViewRange,
  scientificSurfaceRgb,
  zoomSkfViewRange,
  type Dispersion1DHeatmapData,
  type ResolvedDispersionBundle,
  type SkfAnalyticCurvePoint,
  type SkfHeatmapViewRange,
} from "../dispersionModel";
import { dispersionModuleStore, useDispersionSelector } from "../dispersionStore";

export interface Dispersion1DCutCardProps {
  readonly bundle: ResolvedDispersionBundle;
  readonly plotSourceKey?: string | null;
  readonly analyticBadgeLabel?: string | null;
}

const PATH_OPTIONS: readonly { label: string; value: DispersionPathKind }[] = [
  { label: "DE ⊥ H", value: "de" },
  { label: "BV ∥ H", value: "bv" },
  { label: "θ_k", value: "angle" },
  { label: "Γ→X→M→Γ", value: "bz" },
];

type HeatmapScaleMode = "log" | "linear";
type HeatmapZoneMode = "full" | "folded";
type HeatmapDragMode = "box" | "pan";

interface HoverReadout {
  readonly cx: number;
  readonly cy: number;
  readonly kRadPerUm: number;
  readonly freqGHz: number;
  readonly normalizedPower: number;
}

interface DragBoxState {
  readonly active: boolean;
  readonly kind: HeatmapDragMode;
  readonly startX: number;
  readonly startY: number;
  readonly curX: number;
  readonly curY: number;
  readonly moved: boolean;
  readonly startView: SkfHeatmapViewRange;
}

function buildHeatmapOffscreenCanvas(
  heatmap: Dispersion1DHeatmapData,
  scaleMode: HeatmapScaleMode,
  theme: "dark" | "light",
): HTMLCanvasElement | null {
  if (typeof document === "undefined" || heatmap.nK < 2 || heatmap.nF < 2) {
    return null;
  }
  const off = document.createElement("canvas");
  off.width = heatmap.nK;
  off.height = heatmap.nF;
  const offCtx = off.getContext("2d");
  if (!offCtx) return null;

  // 256-entry RGB LUT matching scientificSurfaceHsl
  const lut = new Uint8Array(256 * 3);
  for (let i = 0; i < 256; i++) {
    const [r, g, b] = scientificSurfaceRgb(i / 255, theme);
    lut[i * 3] = r;
    lut[i * 3 + 1] = g;
    lut[i * 3 + 2] = b;
  }

  const img = offCtx.createImageData(heatmap.nK, heatmap.nF);
  const data = img.data;
  const { nK, nF, values } = heatmap;
  for (let ik = 0; ik < nK; ik++) {
    for (let jf = 0; jf < nF; jf++) {
      const raw = values[ik * nF + jf] ?? 0;
      const t =
        scaleMode === "log"
          ? Math.max(0, Math.min(1, (Math.log10(Math.max(1e-4, raw)) + 4) / 4))
          : Math.max(0, Math.min(1, raw));
      const lutIdx = Math.round(t * 255) * 3;
      // Row 0 in ImageData is top (highest frequency nF - 1)
      const py = nF - 1 - jf;
      const dst = (py * nK + ik) * 4;
      data[dst] = lut[lutIdx]!;
      data[dst + 1] = lut[lutIdx + 1]!;
      data[dst + 2] = lut[lutIdx + 2]!;
      data[dst + 3] = 248;
    }
  }
  offCtx.putImageData(img, 0, 0);
  return off;
}

function strokeAnalyticCurve(
  ctx: CanvasRenderingContext2D,
  points: readonly SkfAnalyticCurvePoint[],
  mapKToX: (k: number) => number,
  mapFToY: (f: number) => number,
  color: string,
  haloColor: string,
  lineWidth: number,
  dash: readonly number[],
): void {
  if (points.length < 2) return;
  const trace = () => {
    ctx.beginPath();
    let started = false;
    for (let i = 0; i < points.length; i++) {
      const pt = points[i]!;
      if (!Number.isFinite(pt.kRadPerUm) || !Number.isFinite(pt.freqGHz)) {
        started = false;
        continue;
      }
      const x = mapKToX(pt.kRadPerUm);
      const y = mapFToY(pt.freqGHz);
      if (!started) {
        ctx.moveTo(x, y);
        started = true;
      } else {
        ctx.lineTo(x, y);
      }
    }
  };

  ctx.save();
  ctx.lineJoin = "round";
  ctx.lineCap = "round";
  // Dark halo stroke ensures readability over bright cyan/yellow heatmap peaks
  ctx.setLineDash([]);
  ctx.strokeStyle = haloColor;
  ctx.lineWidth = lineWidth + 2.4;
  trace();
  ctx.stroke();

  ctx.setLineDash([...dash]);
  ctx.strokeStyle = color;
  ctx.lineWidth = lineWidth;
  trace();
  ctx.stroke();
  ctx.restore();
}

function SkfIntensityHeatmapCanvas({
  bundle,
  heatmap,
  showHeatmap,
  scaleMode,
  pathKind,
  angleDeg,
  showAnalyticCurve,
  showPssw,
  showKittelFmr,
  showBvReference,
  showTransverseSubbands,
  viewRange,
  fullRange,
  dragMode,
  onViewRangeChange,
  onPickKf,
}: {
  readonly bundle: ResolvedDispersionBundle;
  readonly heatmap: Dispersion1DHeatmapData;
  readonly showHeatmap: boolean;
  readonly scaleMode: HeatmapScaleMode;
  readonly pathKind: DispersionPathKind;
  readonly angleDeg: number;
  readonly showAnalyticCurve: boolean;
  readonly showPssw: boolean;
  readonly showKittelFmr: boolean;
  readonly showBvReference: boolean;
  readonly showTransverseSubbands: boolean;
  readonly viewRange: SkfHeatmapViewRange;
  readonly fullRange: SkfHeatmapViewRange;
  readonly dragMode: HeatmapDragMode;
  readonly onViewRangeChange: (next: SkfHeatmapViewRange) => void;
  readonly onPickKf: (kRadPerUm: number, freqGHz: number) => void;
}): JSX.Element {
  const hostRef = useRef<HTMLDivElement | null>(null);
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const themeRevision = useThemeRevision();
  const [size, setSize] = useState<{ w: number; h: number }>({ w: 560, h: 296 });
  const [cursorUV, setCursorUV] = useState<{ u: number; v: number }>({ u: 0.5, v: 0.5 });
  const [hover, setHover] = useState<HoverReadout | null>(null);
  const [dragBox, setDragBox] = useState<DragBoxState | null>(null);

  const viewRef = useRef<SkfHeatmapViewRange>(viewRange);
  const fullRef = useRef<SkfHeatmapViewRange>(fullRange);
  const onViewRangeChangeRef = useRef(onViewRangeChange);
  useEffect(() => {
    viewRef.current = viewRange;
    fullRef.current = fullRange;
    onViewRangeChangeRef.current = onViewRangeChange;
  }, [viewRange, fullRange, onViewRangeChange]);

  useEffect(() => {
    const host = hostRef.current;
    if (!host || typeof ResizeObserver !== "function") return;
    const observer = new ResizeObserver((entries) => {
      const rect = entries[0]?.contentRect;
      if (!rect) return;
      const w = Math.max(220, Math.round(rect.width));
      const h = Math.max(220, Math.round(rect.height || 296));
      setSize((prev) => (prev.w === w && prev.h === h ? prev : { w, h }));
    });
    observer.observe(host);
    return () => observer.disconnect();
  }, []);

  const pad = { left: 54, right: 16, top: 12, bottom: 32 };
  const width = size.w;
  const height = size.h;
  const plotW = Math.max(40, width - pad.left - pad.right);
  const plotH = Math.max(40, height - pad.top - pad.bottom);

  const detectedTheme = useMemo<"dark" | "light">(() => {
    void themeRevision;
    if (typeof document === "undefined") return "dark";
    const attr = document.documentElement.dataset.theme;
    return attr === "light" ? "light" : "dark";
  }, [themeRevision]);

  const offscreenCanvas = useMemo(
    () => showHeatmap ? buildHeatmapOffscreenCanvas(heatmap, scaleMode, detectedTheme) : null,
    [detectedTheme, heatmap, scaleMode, showHeatmap],
  );

  const overlayCurves = useMemo(() => {
    if (!showAnalyticCurve && !showKittelFmr && !showBvReference) {
      return null;
    }
    return evaluateAnalyticOverlayCurvesForSkf({
      kMin: viewRange.kMin,
      kMax: viewRange.kMax,
      material: bundle.material,
      physicsRegime: bundle.physicsRegime,
      pathKind,
      angleDeg,
      modelShortName: bundle.modelMeta.shortName,
      secondaryBranchLabel: bundle.secondaryBranchLabel,
      includeSecondary: showAnalyticCurve && showPssw,
      includeOrthogonalComparison: showBvReference,
      showTransverseSubbands: showAnalyticCurve && showTransverseSubbands,
      sampleCount: 180,
    });
  }, [
    angleDeg,
    bundle.material,
    bundle.modelMeta.shortName,
    bundle.physicsRegime,
    bundle.secondaryBranchLabel,
    pathKind,
    showAnalyticCurve,
    showBvReference,
    showKittelFmr,
    showPssw,
    showTransverseSubbands,
    viewRange.kMax,
    viewRange.kMin,
  ]);

  // Hold Alt to zoom the chart without taking over workspace scrolling.
  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const handleWheel = (event: WheelEvent) => {
      if (!event.altKey) return;
      event.preventDefault();
      const rect = canvas.getBoundingClientRect();
      if (rect.width <= 0 || rect.height <= 0) return;
      const cx = ((event.clientX - rect.left) / rect.width) * width;
      const cy = ((event.clientY - rect.top) / rect.height) * height;
      const u = Math.max(0, Math.min(1, (cx - pad.left) / plotW));
      const v = Math.max(0, Math.min(1, 1 - (cy - pad.top) / plotH));

      const cur = viewRef.current;
      const full = fullRef.current;
      const anchorK = cur.kMin + u * (cur.kMax - cur.kMin);
      const anchorF = cur.fMin + v * (cur.fMax - cur.fMin);
      const factor = event.deltaY > 0 ? 1.22 : 1 / 1.22;
      const factorK = event.altKey ? 1 : factor;
      const factorF = event.shiftKey ? 1 : factor;
      onViewRangeChangeRef.current(
        zoomSkfViewRange(cur, full, anchorK, anchorF, factorK, factorF),
      );
    };
    canvas.addEventListener("wheel", handleWheel, { passive: false });
    return () => canvas.removeEventListener("wheel", handleWheel);
  }, [height, pad.left, pad.top, plotH, plotW, width]);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;
    const dpr = typeof window !== "undefined" ? Math.min(2, window.devicePixelRatio || 1) : 1;
    canvas.width = Math.round(width * dpr);
    canvas.height = Math.round(height * dpr);
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    const palette = resolveScientificChartPalette(canvas);

    ctx.clearRect(0, 0, width, height);
    ctx.fillStyle = palette.panelBackground;
    ctx.fillRect(0, 0, width, height);

    const { nK, nF } = heatmap;
    if (nK < 2 || nF < 2) return;

    const kSpan = Math.max(1e-9, viewRange.kMax - viewRange.kMin);
    const fSpan = Math.max(1e-9, viewRange.fMax - viewRange.fMin);
    const fullKSpan = Math.max(1e-9, fullRange.kMax - fullRange.kMin);
    const fullFSpan = Math.max(1e-9, fullRange.fMax - fullRange.fMin);

    const mapKToX = (k: number) => pad.left + ((k - viewRange.kMin) / kSpan) * plotW;
    const mapFToY = (f: number) => pad.top + plotH - ((f - viewRange.fMin) / fSpan) * plotH;

    // 1. Draw zoomed slice of the pre-rasterized offscreen heatmap texture
    ctx.save();
    ctx.beginPath();
    ctx.rect(pad.left, pad.top, plotW, plotH);
    ctx.clip();

    if (offscreenCanvas) {
      const srcX = ((viewRange.kMin - fullRange.kMin) / fullKSpan) * nK;
      const srcW = (kSpan / fullKSpan) * nK;
      const srcY = ((fullRange.fMax - viewRange.fMax) / fullFSpan) * nF;
      const srcH = (fSpan / fullFSpan) * nF;
      ctx.imageSmoothingEnabled = srcW > plotW * 0.6 && srcH > plotH * 0.6;
      ctx.drawImage(offscreenCanvas, srcX, srcY, srcW, srcH, pad.left, pad.top, plotW, plotH);
    }

    // 2. Subtle reference gridlines (including k = 0 axis)
    const kTicks = computeNiceTicks(viewRange.kMin, viewRange.kMax, 6);
    const fTicks = computeNiceTicks(viewRange.fMin, viewRange.fMax, 5);
    ctx.strokeStyle = palette.theme === "light" ? "rgba(20,24,42,0.14)" : "rgba(226,232,255,0.12)";
    ctx.lineWidth = 1;
    ctx.setLineDash([2, 4]);
    for (const kv of kTicks) {
      const x = mapKToX(kv);
      ctx.beginPath();
      ctx.moveTo(x, pad.top);
      ctx.lineTo(x, pad.top + plotH);
      ctx.stroke();
    }
    for (const fv of fTicks) {
      const y = mapFToY(fv);
      ctx.beginPath();
      ctx.moveTo(pad.left, y);
      ctx.lineTo(pad.left + plotW, y);
      ctx.stroke();
    }
    ctx.setLineDash([]);

    if (viewRange.kMin < 0 && viewRange.kMax > 0) {
      const x0 = mapKToX(0);
      ctx.strokeStyle = palette.theme === "light" ? "rgba(20,24,42,0.28)" : "rgba(226,232,255,0.24)";
      ctx.lineWidth = 1;
      ctx.beginPath();
      ctx.moveTo(x0, pad.top);
      ctx.lineTo(x0, pad.top + plotH);
      ctx.stroke();
    }

    const haloColor =
      palette.theme === "light" ? "rgba(255, 255, 255, 0.85)" : "rgba(13, 13, 24, 0.85)";
    const accentPrimary = palette.series[4] ?? palette.accent;
    const accentSecondary = palette.series[7] ?? palette.info;
    const accentComparison = palette.series[1] ?? palette.live;
    const accentKittel = palette.series[3] ?? palette.warning;

    // 3. Kittel FMR horizontal reference line f_0 (k = 0) + diamond marker
    if (showKittelFmr && overlayCurves && Number.isFinite(overlayCurves.fKittelGHz)) {
      const fK = overlayCurves.fKittelGHz;
      if (fK >= viewRange.fMin && fK <= viewRange.fMax) {
        const yK = mapFToY(fK);
        ctx.save();
        ctx.strokeStyle = haloColor;
        ctx.lineWidth = 3.2;
        ctx.beginPath();
        ctx.moveTo(pad.left, yK);
        ctx.lineTo(pad.left + plotW, yK);
        ctx.stroke();

        ctx.strokeStyle = accentKittel;
        ctx.lineWidth = 1.6;
        ctx.setLineDash([6, 4]);
        ctx.beginPath();
        ctx.moveTo(pad.left, yK);
        ctx.lineTo(pad.left + plotW, yK);
        ctx.stroke();
        ctx.setLineDash([]);

        // Diamond marker at (k = 0, f_Kittel) when k = 0 is in view
        if (viewRange.kMin <= 0 && viewRange.kMax >= 0) {
          const x0 = mapKToX(0);
          const r = 5;
          ctx.beginPath();
          ctx.moveTo(x0, yK - r);
          ctx.lineTo(x0 + r, yK);
          ctx.lineTo(x0, yK + r);
          ctx.lineTo(x0 - r, yK);
          ctx.closePath();
          ctx.fillStyle = accentKittel;
          ctx.fill();
          ctx.strokeStyle = haloColor;
          ctx.lineWidth = 1.4;
          ctx.stroke();
        }

        // High-contrast pill label for Kittel FMR
        const kittelText = `Kittel FMR ${formatScientificNumber(fK, 2, "GHz")}`;
        ctx.font = `600 10px ${palette.monoFontFamily}`;
        const tw = ctx.measureText(kittelText).width;
        const pillW = tw + 12;
        const pillH = 17;
        const pillX = pad.left + plotW - pillW - 6;
        const pillY = Math.max(pad.top + 4, Math.min(pad.top + plotH - pillH - 4, yK - pillH - 4));
        ctx.fillStyle =
          palette.theme === "light" ? "rgba(255,255,255,0.9)" : "rgba(18, 18, 30, 0.88)";
        ctx.strokeStyle = accentKittel;
        ctx.lineWidth = 1;
        ctx.beginPath();
        ctx.roundRect(pillX, pillY, pillW, pillH, 4);
        ctx.fill();
        ctx.stroke();
        ctx.fillStyle = accentKittel;
        ctx.textAlign = "left";
        ctx.textBaseline = "middle";
        ctx.fillText(kittelText, pillX + 6, pillY + pillH * 0.5);
        ctx.restore();
      }
    }

    // 4. Analytical dispersion overlay curves (primary, waveguide transverse subbands n_y=2,4, optional PSSW, optional BV/DE comparison)
    const subbandColors = [
      palette.series[7] ?? palette.info,
      palette.series[5] ?? palette.accent,
    ];
    if (overlayCurves) {
      if (showBvReference && overlayCurves.comparisonPoints.length >= 2) {
        strokeAnalyticCurve(
          ctx,
          overlayCurves.comparisonPoints,
          mapKToX,
          mapFToY,
          accentComparison,
          haloColor,
          1.7,
          [5, 4],
        );
      }
      if (showAnalyticCurve && showTransverseSubbands && overlayCurves.transverseSubbands.length > 0) {
        overlayCurves.transverseSubbands.forEach((sub, idx) => {
          if (sub.points.length >= 2) {
            strokeAnalyticCurve(
              ctx,
              sub.points,
              mapKToX,
              mapFToY,
              subbandColors[idx % subbandColors.length]!,
              haloColor,
              1.6,
              idx === 0 ? [5, 3] : [2, 3],
            );
          }
        });
      }
      if (showAnalyticCurve && showPssw && overlayCurves.secondaryPoints.length >= 2) {
        strokeAnalyticCurve(
          ctx,
          overlayCurves.secondaryPoints,
          mapKToX,
          mapFToY,
          accentSecondary,
          haloColor,
          1.6,
          [2, 3],
        );
      }
      if (showAnalyticCurve && overlayCurves.primaryPoints.length >= 2) {
        strokeAnalyticCurve(
          ctx,
          overlayCurves.primaryPoints,
          mapKToX,
          mapFToY,
          accentPrimary,
          haloColor,
          2.2,
          [],
        );
      }
    }

    // 5. Compact translucent overlay legend inside top-left corner
    const legendItems: { label: string; color: string; dash: number[] }[] = [];
    if (showAnalyticCurve && overlayCurves) {
      legendItems.push({ label: overlayCurves.primaryLabel, color: accentPrimary, dash: [] });
      if (showTransverseSubbands && overlayCurves.transverseSubbands.length > 0) {
        overlayCurves.transverseSubbands.forEach((sub, idx) => {
          legendItems.push({
            label: sub.label,
            color: subbandColors[idx % subbandColors.length]!,
            dash: idx === 0 ? [5, 3] : [2, 3],
          });
        });
      }
      if (showPssw && overlayCurves.secondaryLabel) {
        legendItems.push({
          label: overlayCurves.secondaryLabel,
          color: accentSecondary,
          dash: [2, 3],
        });
      }
    }
    if (showBvReference && overlayCurves?.comparisonLabel) {
      legendItems.push({
        label: overlayCurves.comparisonLabel,
        color: accentComparison,
        dash: [5, 3],
      });
    }
    if (showKittelFmr && overlayCurves) {
      const kittelSuffix =
        overlayCurves.fWaveguideCutoffGHz != null
          ? ` (wg f_c=${formatScientificNumber(overlayCurves.fWaveguideCutoffGHz, 2)})`
          : "";
      legendItems.push({
        label: `Kittel f₀ = ${formatScientificNumber(overlayCurves.fKittelGHz, 2, "GHz")}${kittelSuffix}`,
        color: accentKittel,
        dash: [4, 3],
      });
    }
    if (legendItems.length > 0) {
      ctx.save();
      ctx.font = `10px ${palette.fontFamily}`;
      let maxTextW = 0;
      for (const item of legendItems) {
        maxTextW = Math.max(maxTextW, ctx.measureText(item.label).width);
      }
      const boxW = Math.min(plotW - 16, maxTextW + 34);
      const rowH = 15;
      const boxH = legendItems.length * rowH + 8;
      const bx = pad.left + 6;
      const by = pad.top + 6;
      ctx.fillStyle =
        palette.theme === "light" ? "rgba(255, 255, 255, 0.88)" : "rgba(18, 18, 30, 0.84)";
      ctx.strokeStyle = palette.borderControl;
      ctx.lineWidth = 1;
      ctx.beginPath();
      ctx.roundRect(bx, by, boxW, boxH, 5);
      ctx.fill();
      ctx.stroke();

      ctx.textAlign = "left";
      ctx.textBaseline = "middle";
      for (let i = 0; i < legendItems.length; i++) {
        const item = legendItems[i]!;
        const ly = by + 4 + i * rowH + rowH * 0.5;
        ctx.strokeStyle = item.color;
        ctx.lineWidth = 2;
        ctx.setLineDash(item.dash);
        ctx.beginPath();
        ctx.moveTo(bx + 7, ly);
        ctx.lineTo(bx + 23, ly);
        ctx.stroke();
        ctx.setLineDash([]);
        ctx.fillStyle = palette.textPrimary;
        ctx.fillText(item.label, bx + 28, ly);
      }
      ctx.restore();
    }

    // 6. Active zoom selection marquee rectangle (when box-dragging)
    if (dragBox?.active && dragBox.kind === "box" && dragBox.moved) {
      const rx = Math.min(dragBox.startX, dragBox.curX);
      const ry = Math.min(dragBox.startY, dragBox.curY);
      const rw = Math.abs(dragBox.curX - dragBox.startX);
      const rh = Math.abs(dragBox.curY - dragBox.startY);
      ctx.save();
      ctx.fillStyle = "rgba(180, 190, 254, 0.18)";
      ctx.strokeStyle = accentPrimary;
      ctx.lineWidth = 1.4;
      ctx.setLineDash([4, 3]);
      ctx.fillRect(rx, ry, rw, rh);
      ctx.strokeRect(rx, ry, rw, rh);
      ctx.restore();
    }

    // 7. Live hover crosshair + telemetry pill
    if (hover && (!dragBox || !dragBox.moved)) {
      ctx.save();
      ctx.strokeStyle = palette.theme === "light" ? "rgba(20,24,42,0.35)" : "rgba(230,235,255,0.35)";
      ctx.lineWidth = 1;
      ctx.setLineDash([3, 3]);
      ctx.beginPath();
      ctx.moveTo(hover.cx, pad.top);
      ctx.lineTo(hover.cx, pad.top + plotH);
      ctx.moveTo(pad.left, hover.cy);
      ctx.lineTo(pad.left + plotW, hover.cy);
      ctx.stroke();
      ctx.setLineDash([]);

      const dbVal = 10 * Math.log10(Math.max(1e-6, hover.normalizedPower));
      const readout = `k=${formatScientificNumber(hover.kRadPerUm, 1)} rad/µm · f=${formatScientificNumber(hover.freqGHz, 2)} GHz · ${formatScientificNumber(dbVal, 1)} dB`;
      ctx.font = `10px ${palette.monoFontFamily}`;
      const rw = ctx.measureText(readout).width + 12;
      const rh = 17;
      const rx = pad.left + plotW - rw - 6;
      const ry = pad.top + plotH - rh - 6;
      ctx.fillStyle =
        palette.theme === "light" ? "rgba(255, 255, 255, 0.9)" : "rgba(18, 18, 30, 0.88)";
      ctx.strokeStyle = palette.borderControl;
      ctx.lineWidth = 1;
      ctx.beginPath();
      ctx.roundRect(rx, ry, rw, rh, 4);
      ctx.fill();
      ctx.stroke();
      ctx.fillStyle = palette.textPrimary;
      ctx.textAlign = "left";
      ctx.textBaseline = "middle";
      ctx.fillText(readout, rx + 6, ry + rh * 0.5);
      ctx.restore();
    }

    ctx.restore(); // end plot clip

    // 8. Crisp frame border & dynamic ticks
    ctx.strokeStyle = palette.borderControl;
    ctx.lineWidth = 1;
    ctx.strokeRect(pad.left, pad.top, plotW, plotH);

    ctx.fillStyle = palette.textMuted;
    ctx.font = `10px ${palette.monoFontFamily}`;
    ctx.textAlign = "right";
    ctx.textBaseline = "middle";
    for (const fv of fTicks) {
      const y = mapFToY(fv);
      if (y < pad.top - 2 || y > pad.top + plotH + 2) continue;
      ctx.beginPath();
      ctx.moveTo(pad.left - 3, y);
      ctx.lineTo(pad.left, y);
      ctx.stroke();
      ctx.fillText(formatScientificNumber(fv, fSpan < 5 ? 2 : 1), pad.left - 6, y);
    }

    ctx.textAlign = "center";
    ctx.textBaseline = "top";
    for (const kv of kTicks) {
      const x = mapKToX(kv);
      if (x < pad.left - 2 || x > pad.left + plotW + 2) continue;
      ctx.beginPath();
      ctx.moveTo(x, pad.top + plotH);
      ctx.lineTo(x, pad.top + plotH + 3);
      ctx.stroke();
      ctx.fillText(formatScientificNumber(kv, kSpan < 10 ? 1 : 0), x, pad.top + plotH + 5);
    }

    // Axis titles
    ctx.fillStyle = palette.textSecondary;
    ctx.font = `italic 10px ${palette.symbolFontFamily}`;
    ctx.textAlign = "center";
    ctx.textBaseline = "top";
    ctx.fillText("k (rad/μm)", pad.left + plotW * 0.5, pad.top + plotH + 18);

    ctx.save();
    ctx.translate(13, pad.top + plotH * 0.5);
    ctx.rotate(-Math.PI / 2);
    ctx.textAlign = "center";
    ctx.textBaseline = "middle";
    ctx.fillText("f (GHz)", 0, 0);
    ctx.restore();
  }, [
    dragBox,
    fullRange,
    heatmap,
    height,
    hover,
    offscreenCanvas,
    overlayCurves,
    pad.bottom,
    pad.left,
    pad.right,
    pad.top,
    plotH,
    plotW,
    showAnalyticCurve,
    showBvReference,
    showKittelFmr,
    showPssw,
    showTransverseSubbands,
    themeRevision,
    viewRange,
    width,
  ]);

  const canvasCoordsFromEvent = (clientX: number, clientY: number) => {
    const canvas = canvasRef.current;
    if (!canvas) return null;
    const rect = canvas.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) return null;
    const cx = ((clientX - rect.left) / rect.width) * width;
    const cy = ((clientY - rect.top) / rect.height) * height;
    const u = Math.max(0, Math.min(1, (cx - pad.left) / plotW));
    const v = Math.max(0, Math.min(1, 1 - (cy - pad.top) / plotH));
    const kRadPerUm = viewRange.kMin + u * (viewRange.kMax - viewRange.kMin);
    const freqGHz = viewRange.fMin + v * (viewRange.fMax - viewRange.fMin);
    const insidePlot =
      cx >= pad.left && cx <= pad.left + plotW && cy >= pad.top && cy <= pad.top + plotH;
    return { cx, cy, u, v, kRadPerUm, freqGHz, insidePlot };
  };

  const sampleNormalizedPower = (kRadPerUm: number, freqGHz: number): number => {
    const fullK = Math.max(1e-9, fullRange.kMax - fullRange.kMin);
    const fullF = Math.max(1e-9, fullRange.fMax - fullRange.fMin);
    const ik = Math.max(
      0,
      Math.min(heatmap.nK - 1, Math.round(((kRadPerUm - fullRange.kMin) / fullK) * (heatmap.nK - 1))),
    );
    const jf = Math.max(
      0,
      Math.min(heatmap.nF - 1, Math.round(((freqGHz - fullRange.fMin) / fullF) * (heatmap.nF - 1))),
    );
    return heatmap.values[ik * heatmap.nF + jf] ?? 0;
  };

  const handlePointerDown = (event: PointerEvent<HTMLCanvasElement>) => {
    if (heatmap.nK < 2 || heatmap.nF < 2) return;
    if (event.button !== 0 && event.button !== 1) return;
    const pt = canvasCoordsFromEvent(event.clientX, event.clientY);
    if (!pt || !pt.insidePlot) return;
    event.currentTarget.setPointerCapture(event.pointerId);
    const effectiveKind: HeatmapDragMode =
      event.button === 1 || event.altKey ? "pan" : dragMode;
    setDragBox({
      active: true,
      kind: effectiveKind,
      startX: pt.cx,
      startY: pt.cy,
      curX: pt.cx,
      curY: pt.cy,
      moved: false,
      startView: viewRange,
    });
  };

  const handlePointerMove = (event: PointerEvent<HTMLCanvasElement>) => {
    const pt = canvasCoordsFromEvent(event.clientX, event.clientY);
    if (!pt) return;
    if (pt.insidePlot) {
      setHover({
        cx: pt.cx,
        cy: pt.cy,
        kRadPerUm: pt.kRadPerUm,
        freqGHz: pt.freqGHz,
        normalizedPower: sampleNormalizedPower(pt.kRadPerUm, pt.freqGHz),
      });
    } else {
      setHover(null);
    }

    if (!dragBox?.active) return;
    const dx = pt.cx - dragBox.startX;
    const dy = pt.cy - dragBox.startY;
    const moved = dragBox.moved || Math.hypot(dx, dy) >= 5;
    if (dragBox.kind === "pan" && moved) {
      const kSpan = dragBox.startView.kMax - dragBox.startView.kMin;
      const fSpan = dragBox.startView.fMax - dragBox.startView.fMin;
      const deltaK = -(dx / plotW) * kSpan;
      const deltaF = (dy / plotH) * fSpan;
      onViewRangeChange(panSkfViewRange(dragBox.startView, fullRange, deltaK, deltaF));
    }
    setDragBox({
      ...dragBox,
      curX: Math.max(pad.left, Math.min(pad.left + plotW, pt.cx)),
      curY: Math.max(pad.top, Math.min(pad.top + plotH, pt.cy)),
      moved,
    });
  };

  const handlePointerUp = (event: PointerEvent<HTMLCanvasElement>) => {
    if (!dragBox?.active) return;
    if (event.currentTarget.hasPointerCapture(event.pointerId)) {
      event.currentTarget.releasePointerCapture(event.pointerId);
    }
    const pt = canvasCoordsFromEvent(event.clientX, event.clientY);
    if (!dragBox.moved && pt) {
      setCursorUV({ u: pt.u, v: pt.v });
      onPickKf(pt.kRadPerUm, pt.freqGHz);
    } else if (dragBox.kind === "box" && dragBox.moved) {
      const x0 = Math.min(dragBox.startX, dragBox.curX);
      const x1 = Math.max(dragBox.startX, dragBox.curX);
      const y0 = Math.min(dragBox.startY, dragBox.curY);
      const y1 = Math.max(dragBox.startY, dragBox.curY);
      if (x1 - x0 >= 8 && y1 - y0 >= 8) {
        const u0 = Math.max(0, Math.min(1, (x0 - pad.left) / plotW));
        const u1 = Math.max(0, Math.min(1, (x1 - pad.left) / plotW));
        const v1 = Math.max(0, Math.min(1, 1 - (y0 - pad.top) / plotH));
        const v0 = Math.max(0, Math.min(1, 1 - (y1 - pad.top) / plotH));
        const kSpan = dragBox.startView.kMax - dragBox.startView.kMin;
        const fSpan = dragBox.startView.fMax - dragBox.startView.fMin;
        onViewRangeChange({
          kMin: dragBox.startView.kMin + u0 * kSpan,
          kMax: dragBox.startView.kMin + u1 * kSpan,
          fMin: dragBox.startView.fMin + v0 * fSpan,
          fMax: dragBox.startView.fMin + v1 * fSpan,
        });
      }
    }
    setDragBox(null);
  };

  const handleKeyDown = (event: KeyboardEvent<HTMLCanvasElement>) => {
    const kCenter = 0.5 * (viewRange.kMin + viewRange.kMax);
    const fCenter = 0.5 * (viewRange.fMin + viewRange.fMax);
    if (event.key === "+" || event.key === "=") {
      event.preventDefault();
      onViewRangeChange(zoomSkfViewRange(viewRange, fullRange, kCenter, fCenter, 0.72, 0.72));
      return;
    }
    if (event.key === "-" || event.key === "_") {
      event.preventDefault();
      onViewRangeChange(zoomSkfViewRange(viewRange, fullRange, kCenter, fCenter, 1 / 0.72, 1 / 0.72));
      return;
    }
    if (event.key === "0") {
      event.preventDefault();
      onViewRangeChange(fullRange);
      return;
    }
    if (event.key === "f" || event.key === "F") {
      event.preventDefault();
      onViewRangeChange(computeSkfSignalFitRange(heatmap));
      return;
    }
    const step = event.shiftKey ? 0.1 : 0.04;
    if (event.ctrlKey || event.metaKey) {
      const kSpan = viewRange.kMax - viewRange.kMin;
      const fSpan = viewRange.fMax - viewRange.fMin;
      if (event.key === "ArrowRight") {
        event.preventDefault();
        onViewRangeChange(panSkfViewRange(viewRange, fullRange, kSpan * 0.15, 0));
        return;
      }
      if (event.key === "ArrowLeft") {
        event.preventDefault();
        onViewRangeChange(panSkfViewRange(viewRange, fullRange, -kSpan * 0.15, 0));
        return;
      }
      if (event.key === "ArrowUp") {
        event.preventDefault();
        onViewRangeChange(panSkfViewRange(viewRange, fullRange, 0, fSpan * 0.15));
        return;
      }
      if (event.key === "ArrowDown") {
        event.preventDefault();
        onViewRangeChange(panSkfViewRange(viewRange, fullRange, 0, -fSpan * 0.15));
        return;
      }
    }

    let { u, v } = cursorUV;
    if (event.key === "ArrowRight") u = Math.min(1, u + step);
    else if (event.key === "ArrowLeft") u = Math.max(0, u - step);
    else if (event.key === "ArrowUp") v = Math.min(1, v + step);
    else if (event.key === "ArrowDown") v = Math.max(0, v - step);
    else if (event.key === "Home") {
      u = 0.5;
      v = 0.5;
    } else if (event.key !== "Enter" && event.key !== " ") {
      return;
    }
    event.preventDefault();
    setCursorUV({ u, v });
    const kVal = viewRange.kMin + u * (viewRange.kMax - viewRange.kMin);
    const fVal = viewRange.fMin + v * (viewRange.fMax - viewRange.fMin);
    onPickKf(kVal, fVal);
  };

  return (
    <div ref={hostRef} style={{ width: "100%", height: "296px", minInlineSize: 0 }}>
      <canvas
        ref={canvasRef}
        tabIndex={0}
        role="application"
        aria-roledescription="interactive zoomable S(k, f) dispersion heatmap"
        onPointerDown={handlePointerDown}
        onPointerMove={handlePointerMove}
        onPointerUp={handlePointerUp}
        onPointerCancel={(event) => {
          if (event.currentTarget.hasPointerCapture?.(event.pointerId)) {
            event.currentTarget.releasePointerCapture(event.pointerId);
          }
          setDragBox(null);
          setHover(null);
        }}
        onLostPointerCapture={() => {
          setDragBox(null);
        }}
        onPointerLeave={() => {
          setHover(null);
          if (!dragBox?.active) return;
          setDragBox(null);
        }}
        onDoubleClick={() => onViewRangeChange(fullRange)}
        onKeyDown={handleKeyDown}
        aria-label={`Simulated 1D S(k, f) dispersion intensity heatmap (${heatmap.label}); scroll wheel or +/- to zoom, drag to box-zoom or pan, double-click or 0 to reset, click or Arrow keys to pick (k, f)`}
        data-slot="dispersion-1d-skf-heatmap"
        style={{
          display: "block",
          width: "100%",
          height: "100%",
          cursor: dragBox?.kind === "pan" || dragMode === "pan" ? "grab" : "crosshair",
          borderRadius: "var(--fm-radius-sm)",
        }}
      />
    </div>
  );
}

/**
 * 1D Dispersion Cut f(k) + Twin |v_g(k)| (km/s) + Zoomable S(k, f) Heatmap with
 * Kalinikos–Slavin & Kittel FMR analytical overlays.
 */
export function Dispersion1DCutCard({
  bundle,
  analyticBadgeLabel,
  plotSourceKey = null,
}: Dispersion1DCutCardProps): JSX.Element {
  const analysisContext = useAnalysisContextStore();
  const pathKind = useDispersionSelector((s) => s.pathKind);
  const angleDeg = useDispersionSelector((s) => s.angleDeg);
  const showPssw = useDispersionSelector((s) => s.showPssw);
  const showKittelFmr = useDispersionSelector((s) => s.showKittelFmr);
  const showBvReference = useDispersionSelector((s) => s.showBvReference);
  const showTransverseSubbands = useDispersionSelector((s) => s.showTransverseSubbands);
  const ridgeSnrThresholdDb = useDispersionSelector((s) => s.ridgeSnrThresholdDb);
  const suppressRidgeCutoffArtifacts = useDispersionSelector((s) => s.suppressRidgeCutoffArtifacts);
  const showCutHeatmap = useDispersionSelector((s) => s.showCutHeatmap);
  const showCutLines = useDispersionSelector((s) => s.showCutLines);
  const showCutPoints = useDispersionSelector((s) => s.showCutPoints);
  const showSignedVg = useDispersionSelector((s) => s.showSignedVg);
  const analyticOverlayEnabled = useAnalysisContextSelector((s) => s.analyticOverlayEnabled);
  const [heatmapScale, setHeatmapScale] = useState<HeatmapScaleMode>("log");
  const [heatmapZone, setHeatmapZone] = useState<HeatmapZoneMode>("full");
  const [dragMode, setDragMode] = useState<HeatmapDragMode>("box");

  const activeSkfHeatmap =
    heatmapZone === "folded" && bundle.simulated1DFoldedHeatmap
      ? bundle.simulated1DFoldedHeatmap
      : bundle.trajectoryHeatmap;

  const fullRange = useMemo<SkfHeatmapViewRange>(
    () =>
      activeSkfHeatmap
        ? fullSkfHeatmapRange(activeSkfHeatmap)
        : { kMin: -1, kMax: 1, fMin: 0, fMax: 1 },
    [activeSkfHeatmap],
  );

  const rangeKey = JSON.stringify([
    plotSourceKey, bundle.activeDerivedDataset?.id, heatmapZone,
    activeSkfHeatmap?.nK, activeSkfHeatmap?.nF,
    fullRange.kMin, fullRange.kMax, fullRange.fMin, fullRange.fMax,
  ]);
  const [cutZoom, setCutZoom] = useState<{ key: string; range: SkfHeatmapViewRange } | null>(null);
  const initialRange = useMemo(() => {
    if (!activeSkfHeatmap) return fullRange;
    const fitted = computeSkfSignalFitRange(activeSkfHeatmap);
    const fullK = Math.max(1e-9, fullRange.kMax - fullRange.kMin);
    return fitted.kMax - fitted.kMin < fullK * 0.65 ? fitted : fullRange;
  }, [activeSkfHeatmap, fullRange]);
  const viewRange = cutZoom?.key === rangeKey ? cutZoom.range : initialRange;
  const setViewRange = useCallback((range: SkfHeatmapViewRange) => {
    setCutZoom({ key: rangeKey, range });
  }, [rangeKey]);

  const zoomed = isSkfRangeZoomed(viewRange, fullRange);

  const filteredRidge = useMemo(() => {
    if (!activeSkfHeatmap) return null;
    return extractFilteredSkfRidgePoints({
      kAxisRadPerUm: activeSkfHeatmap.kAxisRadPerUm,
      freqAxisGHz: activeSkfHeatmap.freqAxisGHz,
      normValues: activeSkfHeatmap.values,
      axisAngleDeg: activeSkfHeatmap.axisAngleDeg ?? 0,
      snrThresholdDb: ridgeSnrThresholdDb,
      suppressCutoffArtifacts: suppressRidgeCutoffArtifacts,
    });
  }, [activeSkfHeatmap, ridgeSnrThresholdDb, suppressRidgeCutoffArtifacts]);

  const cutUsesHeatmapAxis = Boolean(activeSkfHeatmap && pathKind !== "bz");
  const relativeTrajectoryAngle = activeSkfHeatmap && bundle.material.referenceAzimuthDeg != null
    ? (activeSkfHeatmap.axisAngleDeg ?? 0) - bundle.material.referenceAzimuthDeg
    : null;
  const showCut = showCutLines && (bundle.hasSimulated2DGrid || (
    analyticOverlayEnabled && (!cutUsesHeatmapAxis || relativeTrajectoryAngle !== null)
  ));

  // Synchronized 1D analytical overlay for the bottom ECharts cut whenever S(k, f) heatmap is active
  // (or when 2D waveguide confinement w > 0 is enabled) so top heatmap & bottom 1D Cut match 1:1.
  const syncedCutOverlay = useMemo(() => {
    if (!analyticOverlayEnabled || bundle.hasSimulated2DGrid || pathKind === "bz") return null;
    if (activeSkfHeatmap && relativeTrajectoryAngle === null) return null;
    const hasWaveguide =
      bundle.material.waveguideWidthNm != null && bundle.material.waveguideWidthNm > 0;
    if (!activeSkfHeatmap && !hasWaveguide) return null;
    const kMin = activeSkfHeatmap
      ? viewRange.kMin
      : (bundle.path1D.k[0] ?? -10);
    const kMax = activeSkfHeatmap
      ? viewRange.kMax
      : (bundle.path1D.k[bundle.path1D.k.length - 1] ?? 10);
    return evaluateAnalyticOverlayCurvesForSkf({
      kMin,
      kMax,
      material: bundle.material,
      physicsRegime: bundle.physicsRegime,
      pathKind: relativeTrajectoryAngle !== null ? "angle" : pathKind,
      angleDeg: relativeTrajectoryAngle ?? angleDeg,
      modelShortName: bundle.modelMeta.shortName,
      secondaryBranchLabel: bundle.secondaryBranchLabel,
      includeSecondary: showPssw,
      includeOrthogonalComparison: false,
      showTransverseSubbands,
      sampleCount: 180,
    });
  }, [
    activeSkfHeatmap,
    analyticOverlayEnabled,
    angleDeg,
    bundle.hasSimulated2DGrid,
    bundle.material,
    bundle.modelMeta.shortName,
    bundle.path1D.k,
    bundle.physicsRegime,
    bundle.secondaryBranchLabel,
    pathKind,
    relativeTrajectoryAngle,
    showPssw,
    showTransverseSubbands,
    viewRange.kMax,
    viewRange.kMin,
  ]);

  const path = bundle.path1D;

  const displayedRidgePoints = useMemo(() => {
    if (!showCutPoints || pathKind === "bz") return [];
    const src = filteredRidge ? filteredRidge.points : bundle.trajectoryPoints;
    if (!cutUsesHeatmapAxis) return src;
    return src.filter(
      (pt) => pt.kCoordRadPerUm >= viewRange.kMin && pt.kCoordRadPerUm <= viewRange.kMax,
    );
  }, [bundle.trajectoryPoints, cutUsesHeatmapAxis, filteredRidge, pathKind, showCutPoints, viewRange.kMax, viewRange.kMin]);

  const optionBuilder = useCallback(
    (palette: ResolvedChartThemePalette): EChartsOption => {
      const accentMauve = palette.series[4] ?? palette.accent;
      const tealTone = palette.series[1] ?? palette.live;
      const skyTone = palette.series[7] ?? palette.info;
      const peachTone = palette.series[3] ?? palette.warning;
      const lavenderTone = palette.series[5] ?? palette.accent;

      const fSeriesData = syncedCutOverlay
        ? syncedCutOverlay.primaryPoints.map((pt) => [pt.kRadPerUm, pt.freqGHz])
        : path.k.map((kVal, idx) => [kVal, path.fGHz[idx] ?? 0]);
      const vgSeriesData = syncedCutOverlay
        ? syncedCutOverlay.primaryPoints.map((pt, idx) => {
            const vgSigned = syncedCutOverlay.primaryVgSignedKmPerS[idx] ?? 0;
            return [pt.kRadPerUm, showSignedVg ? vgSigned : Math.abs(vgSigned)];
          })
        : path.k.map((kVal, idx) => [
            kVal,
            (showSignedVg ? path.vgSignedKmPerS : path.vgKmPerS)[idx] ?? 0,
          ]);
      const vgSeriesLabel = showSignedVg ? "v_g(k) (km/s)" : "|v_g(k)| (km/s)";

      const primarySeriesName = syncedCutOverlay
        ? syncedCutOverlay.primaryLabel
        : bundle.isAnalyticModel
          ? `f(k) [${bundle.modelMeta.shortName}]`
          : "f(k) [Sim]";

      const series: NonNullable<EChartsOption["series"]> = showCut ? [
        {
          id: "cut-frequency",
          name: primarySeriesName,
          type: "line",
          yAxisIndex: 0,
          showSymbol: false,
          smooth: false,
          data: fSeriesData,
          lineStyle: { color: accentMauve, width: 2 },
          itemStyle: { color: accentMauve },
          ...(analyticOverlayEnabled && showKittelFmr && Number.isFinite(bundle.fKittelGHz)
            ? {
                markLine: {
                  silent: true,
                  symbol: ["none", "none"],
                  lineStyle: { color: peachTone, type: "dashed", width: 1.4 },
                  label: {
                    show: true,
                    position: "insideEndTop",
                    formatter: `Kittel f₀ = ${formatScientificNumber(bundle.fKittelGHz, 2, "GHz")}`,
                    color: peachTone,
                    fontSize: 10,
                    fontFamily: palette.monoFontFamily,
                  },
                  data: [{ yAxis: bundle.fKittelGHz }],
                },
              }
            : {}),
        },
        {
          id: "cut-velocity",
          name: vgSeriesLabel,
          type: "line",
          yAxisIndex: 1,
          showSymbol: false,
          smooth: false,
          data: vgSeriesData,
          lineStyle: { color: tealTone, width: 1.5, type: "dashed" },
          itemStyle: { color: tealTone },
          ...(showSignedVg
            ? {
                markLine: {
                  silent: true,
                  symbol: "none",
                  lineStyle: { color: palette.borderControl, type: "dotted", width: 1 },
                  label: { show: false },
                  data: [{ yAxis: 0 }],
                },
              }
            : {}),
        },
      ] : [];

      if (syncedCutOverlay && showCut) {
        if (showPssw && syncedCutOverlay.secondaryPoints.length > 0 && syncedCutOverlay.secondaryLabel) {
          series.push({
            id: "cut-secondary",
            name: syncedCutOverlay.secondaryLabel,
            type: "line",
            yAxisIndex: 0,
            showSymbol: false,
            data: syncedCutOverlay.secondaryPoints.map((pt) => [pt.kRadPerUm, pt.freqGHz]),
            lineStyle: { color: skyTone, width: 1.5, type: "dotted" },
            itemStyle: { color: skyTone },
          });
        }
        if (showTransverseSubbands) {
          syncedCutOverlay.transverseSubbands.forEach((sub, idx) => {
            const c = idx === 0 ? skyTone : lavenderTone;
            series.push({
              id: `cut-subband-${idx}`,
              name: sub.label,
              type: "line",
              yAxisIndex: 0,
              showSymbol: false,
              data: sub.points.map((pt) => [pt.kRadPerUm, pt.freqGHz]),
              lineStyle: { color: c, width: 1.4, type: idx === 0 ? "dashed" : "dotted" },
              itemStyle: { color: c },
            });
          });
        }
      } else if (showCut && showPssw && path.psswFGHz) {
        series.push({
          id: "cut-secondary",
          name: bundle.secondaryBranchLabel,
          type: "line",
          yAxisIndex: 0,
          showSymbol: false,
          data: path.k.map((kVal, idx) => [kVal, path.psswFGHz?.[idx] ?? 0]),
          lineStyle: { color: skyTone, width: 1.5, type: "dotted" },
          itemStyle: { color: skyTone },
        });
      }

      if (displayedRidgePoints.length > 0) {
        series.push({
          id: "cut-trajectory-points",
          name: "S(k, f) ridge points",
          type: "scatter",
          yAxisIndex: 0,
          symbolSize: 5,
          data: displayedRidgePoints.map((pt) => [pt.kCoordRadPerUm, pt.freqGHz]),
          itemStyle: { color: peachTone },
        });
      }

      return {
        animation: false,
        backgroundColor: "transparent",
        tooltip: {
          trigger: "axis",
          backgroundColor: palette.tooltipBackground,
          borderColor: palette.borderControl,
          borderWidth: 1,
          textStyle: { color: palette.textPrimary, fontFamily: palette.fontFamily, fontSize: 11 },
        },
        legend: {
          top: 2,
          left: "center",
          type: "scroll",
          itemWidth: 8,
          itemHeight: 8,
          icon: "roundRect",
          textStyle: { color: palette.textSecondary, fontFamily: palette.fontFamily, fontSize: 11 },
        },
        dataZoom: [
          {
            type: "inside",
            xAxisIndex: 0,
            filterMode: "none",
            zoomOnMouseWheel: "alt",
            moveOnMouseMove: true,
          },
          {
            type: "inside",
            yAxisIndex: 0,
            filterMode: "none",
            zoomOnMouseWheel: "shift",
          },
        ],
        grid: { left: 58, right: 62, top: 56, bottom: 38 },
        xAxis: {
          type: "value",
          ...(cutUsesHeatmapAxis
            ? {
                min: Math.floor(viewRange.kMin),
                max: Math.ceil(viewRange.kMax),
              }
            : {}),
          name: pathKind === "bz" ? "Path s (rad/μm)" : "k (rad/μm)",
          nameLocation: "middle",
          nameGap: 22,
          nameTextStyle: { color: palette.textMuted, fontFamily: palette.symbolFontFamily, fontStyle: "italic" },
          axisLabel: {
            color: palette.textMuted,
            fontFamily: palette.fontFamily,
            fontSize: 11,
            formatter: (v: number) => formatScientificNumber(v, Math.abs(viewRange.kMax - viewRange.kMin) < 10 ? 1 : 0),
          },
          axisLine: { lineStyle: { color: palette.borderControl } },
          splitLine: { show: false },
        },
        yAxis: [
          {
            type: "value",
            ...(cutUsesHeatmapAxis
              ? {
                  min: Math.floor(viewRange.fMin),
                  max: Math.ceil(viewRange.fMax),
                }
              : {}),
            name: "f (GHz)",
            nameGap: 14,
            nameTextStyle: { color: palette.textMuted, fontFamily: palette.symbolFontFamily, fontStyle: "italic" },
            axisLabel: {
              color: palette.textMuted,
              fontFamily: palette.fontFamily,
              fontSize: 11,
              formatter: (v: number) => formatScientificNumber(v, Math.abs(viewRange.fMax - viewRange.fMin) < 5 ? 1 : 0),
            },
            axisLine: { show: true, lineStyle: { color: palette.borderControl } },
            splitLine: { show: true, lineStyle: { color: palette.borderSubtle, type: "dashed" } },
          },
          {
            type: "value",
            show: showCut,
            name: showSignedVg ? "v_g (km/s)" : "|v_g| (km/s)",
            nameGap: 14,
            nameTextStyle: { color: tealTone, fontFamily: palette.symbolFontFamily, fontStyle: "italic" },
            axisLabel: { color: tealTone, fontFamily: palette.fontFamily, fontSize: 11 },
            axisLine: { show: true, lineStyle: { color: tealTone } },
            splitLine: { show: false },
          },
        ],
        series,
      };
    },
    [
      analyticOverlayEnabled,
      cutUsesHeatmapAxis,
      bundle.fKittelGHz,
      bundle.isAnalyticModel,
      bundle.modelMeta.shortName,
      bundle.secondaryBranchLabel,
      displayedRidgePoints,
      path,
      pathKind,
      showCut,
      showKittelFmr,
      showPssw,
      showSignedVg,
      showTransverseSubbands,
      syncedCutOverlay,
      viewRange.fMax,
      viewRange.fMin,
      viewRange.kMax,
      viewRange.kMin,
    ],
  );

  const pickTrajectoryPoint = useCallback(
    (k: number, frequencyGHz: number) => {
      const angle = ((activeSkfHeatmap?.axisAngleDeg ?? 0) * Math.PI) / 180;
      const picked = handleDispersionPointPick(
        k * Math.cos(angle), k * Math.sin(angle), bundle, analysisContext,
        { frequencyGHz, fromSimulation: true },
      );
      dispersionModuleStore.setSelectedPoint(picked.selectedPoint);
    },
    [activeSkfHeatmap?.axisAngleDeg, analysisContext, bundle],
  );

  const handlePointSelect = useCallback(
    (params: ScientificEChartPointSelectParams) => {
      if (params.seriesId === "cut-velocity" || !Array.isArray(params.value)) return;
      const [k, frequencyGHz] = params.value as [unknown, unknown];
      if (typeof k !== "number" || typeof frequencyGHz !== "number") return;

      if (params.seriesId === "cut-trajectory-points") {
        pickTrajectoryPoint(k, frequencyGHz);
        return;
      }
      const referenceAngle = relativeTrajectoryAngle ?? (pathKind === "de" ? 90 : pathKind === "bv" ? 0 : angleDeg);
      const angle = referenceAngle * Math.PI / 180;
      const idx = params.dataIndex;
      const kz = syncedCutOverlay ? k * Math.cos(angle) : path.kzRadPerUm[idx];
      const ky = syncedCutOverlay ? k * Math.sin(angle) : path.kyRadPerUm[idx];
      if (kz === undefined || ky === undefined) return;
      const picked = handleDispersionPointPick(
        kz, ky, bundle, analysisContext,
        { frequencyGHz, fromSimulation: bundle.hasSimulated2DGrid },
      );
      dispersionModuleStore.setSelectedPoint(picked.selectedPoint);
    },
    [analysisContext, angleDeg, bundle, path, pathKind, pickTrajectoryPoint, relativeTrajectoryAngle, syncedCutOverlay],
  );

  let maxVg = 0;
  let maxLdec = 0;
  for (let i = 0; i < path.vgKmPerS.length; i++) {
    const vg = path.vgKmPerS[i] ?? 0;
    const ld = path.lDecUm[i] ?? 0;
    if (vg > maxVg) maxVg = vg;
    if (ld > maxLdec) maxLdec = ld;
  }

  const kCenter = 0.5 * (viewRange.kMin + viewRange.kMax);
  const fCenter = 0.5 * (viewRange.fMin + viewRange.fMax);
  const comparisonToggleLabel = pathKind === "bv" ? "DE ⊥ H" : "BV ∥ H";

  return (
    <section
      className="fm-analysis-plots__panel"
      aria-label="1D Dispersion Cut and Group Velocity"
      style={{ display: "flex", flexDirection: "column", minInlineSize: 0 }}
    >
      <header className="fm-analysis-plots__header">
        <div style={{ display: "flex", alignItems: "center", gap: "var(--fm-space-2)", minInlineSize: 0, flexWrap: "wrap" }}>
          <h3>
            1D Cut{" "}
            <span style={{ fontFamily: "var(--fm-font-symbol)", fontStyle: "italic" }}>
              f(k) &amp; |v_g(k)|
            </span>
          </h3>
          {bundle.trajectoryHeatmap && (
            <Badge variant="accent">S(k, f): {bundle.trajectoryHeatmap.label}</Badge>
          )}
          {bundle.isAnalyticModel && analyticOverlayEnabled && (
            <Badge variant="warning">
              {analyticBadgeLabel ?? "ANALYTIC MODEL"}
            </Badge>
          )}
        </div>
        <div style={{ display: "flex", alignItems: "center", gap: "var(--fm-space-2)", flexWrap: "wrap" }}>
          <Button
            size="sm"
            variant={analyticOverlayEnabled ? "secondary" : "ghost"}
            aria-pressed={analyticOverlayEnabled}
            onClick={() => analysisContext.setAnalyticOverlayEnabled(!analyticOverlayEnabled)}
          >
            Analytical model
          </Button>
          <Button
            size="sm"
            disabled={!analyticOverlayEnabled && !bundle.hasSimulated2DGrid}
            variant={showCutLines ? "secondary" : "ghost"}
            aria-pressed={showCut}
            onClick={() => dispersionModuleStore.patchState({ showCutLines: !showCutLines })}
          >
            Dispersion lines
          </Button>
          {(bundle.trajectoryPoints.length > 0 || bundle.trajectoryHeatmap) && (
            <Button
              size="sm"
              variant={showCutPoints ? "secondary" : "ghost"}
              aria-pressed={showCutPoints}
              onClick={() => dispersionModuleStore.patchState({ showCutPoints: !showCutPoints })}
            >
              Ridge points
            </Button>
          )}
          <SegmentedControl
            aria-label="1D dispersion cut path"
            options={PATH_OPTIONS}
            value={pathKind}
            onValueChange={(next) => dispersionModuleStore.patchState({ pathKind: next })}
          />
          {pathKind === "angle" && (
            <div style={{ display: "inline-flex", alignItems: "center", gap: "var(--fm-space-2)", minWidth: 130 }}>
              <span style={{ fontFamily: "var(--fm-font-symbol)", fontStyle: "italic", fontSize: "var(--fm-font-size-xs)" }}>
                θ_k
              </span>
              <Slider
                aria-label="Propagation angle theta_k"
                min={0}
                max={90}
                step={1}
                value={[angleDeg]}
                onValueChange={(vals) => {
                  const v = vals[0];
                  if (v !== undefined) dispersionModuleStore.patchState({ angleDeg: v });
                }}
              />
              <span style={{ fontSize: "var(--fm-font-size-xs)", fontVariantNumeric: "tabular-nums" }}>
                {formatScientificNumber(angleDeg, 0, "°")}
              </span>
            </div>
          )}
        </div>
      </header>

      <div className="fm-analysis-plots__chart-frame fm-analysis-plots__chart-frame--fit">
        {activeSkfHeatmap ? (
          <div
            style={{
              display: "flex",
              flexDirection: "column",
              gap: "var(--fm-space-2)",
              marginBottom: "var(--fm-space-2)",
            }}
          >
            {/* Primary heatmap header: title + scale & zone toggles */}
            <div
              style={{
                display: "flex",
                alignItems: "center",
                justifyContent: "space-between",
                gap: "var(--fm-space-2)",
                flexWrap: "wrap",
              }}
            >
              <span
                style={{
                  fontSize: "var(--fm-font-size-xs)",
                  color: "var(--fm-text-secondary)",
                }}
              >
                Simulated{" "}
                <em style={{ fontFamily: "var(--fm-font-symbol)" }}>S(k, f)</em>{" "}
                Map ({activeSkfHeatmap.nK}×{activeSkfHeatmap.nF}) · Alt+wheel zoom · drag{" "}
                {dragMode === "box" ? "box to zoom" : "to pan"} · double-click reset
              </span>
              <div style={{ display: "flex", alignItems: "center", gap: "var(--fm-space-2)", flexWrap: "wrap" }}>
                <SegmentedControl<HeatmapScaleMode>
                  aria-label="S(k, f) intensity scale"
                  columns={2}
                  options={[
                    { value: "log", label: "Log dB" },
                    { value: "linear", label: "Linear" },
                  ]}
                  value={heatmapScale}
                  onValueChange={setHeatmapScale}
                />
                {bundle.simulated1DFoldedHeatmap ? (
                  <SegmentedControl<HeatmapZoneMode>
                    aria-label="Brillouin zone view"
                    columns={2}
                    options={[
                      { value: "full", label: "Full BZ" },
                      { value: "folded", label: "1st BZ" },
                    ]}
                    value={heatmapZone}
                    onValueChange={setHeatmapZone}
                  />
                ) : null}
              </div>
            </div>

            {analyticOverlayEnabled && relativeTrajectoryAngle === null && (
              <span className="fm-analysis-plots__physical-context">
                Set the in-plane reference azimuth in Spin-Wave Model to align the analytical curve.
              </span>
            )}

            {/* Interactive Zoom & Analytical Overlay Toolbar */}
            <div
              role="toolbar"
              aria-label="S(k, f) heatmap zoom and analytical overlay controls"
              style={{
                display: "flex",
                alignItems: "center",
                justifyContent: "space-between",
                gap: "var(--fm-space-2)",
                flexWrap: "wrap",
              }}
            >
              <div style={{ display: "flex", alignItems: "center", gap: "var(--fm-space-1)", flexWrap: "wrap" }}>
                <Button
                  type="button"
                  size="sm"
                  variant="secondary"
                  aria-label="Fit zoom to spin-wave signal"
                  onClick={() => setViewRange(computeSkfSignalFitRange(activeSkfHeatmap))}
                  style={{ minBlockSize: 26, gap: 4 }}
                >
                  <Maximize2 size={12} aria-hidden="true" />
                  Fit Signal
                </Button>
                <Button
                  type="button"
                  size="sm"
                  variant="ghost"
                  aria-label="Zoom in S(k, f) map"
                  onClick={() =>
                    setViewRange(zoomSkfViewRange(viewRange, fullRange, kCenter, fCenter, 0.65, 0.65))
                  }
                  style={{ minBlockSize: 26, minInlineSize: 28, paddingInline: 6 }}
                >
                  <ZoomIn size={13} aria-hidden="true" />
                </Button>
                <Button
                  type="button"
                  size="sm"
                  variant="ghost"
                  aria-label="Zoom out S(k, f) map"
                  onClick={() =>
                    setViewRange(
                      zoomSkfViewRange(viewRange, fullRange, kCenter, fCenter, 1 / 0.65, 1 / 0.65),
                    )
                  }
                  style={{ minBlockSize: 26, minInlineSize: 28, paddingInline: 6 }}
                >
                  <ZoomOut size={13} aria-hidden="true" />
                </Button>
                <Button
                  type="button"
                  size="sm"
                  variant="ghost"
                  aria-label="Reset S(k, f) zoom to full range"
                  disabled={!zoomed}
                  onClick={() => setViewRange(fullRange)}
                  style={{ minBlockSize: 26, gap: 4 }}
                >
                  <RotateCcw size={12} aria-hidden="true" />
                  Reset
                </Button>
                <SegmentedControl<HeatmapDragMode>
                  aria-label="Heatmap drag interaction mode"
                  columns={2}
                  options={[
                    { value: "box", label: "Box" },
                    { value: "pan", label: "Pan" },
                  ]}
                  value={dragMode}
                  onValueChange={setDragMode}
                />
              </div>

              <div style={{ display: "flex", alignItems: "center", gap: "var(--fm-space-1)", flexWrap: "wrap" }}>
                <Button
                  type="button"
                  size="sm"
                  variant={showCutHeatmap ? "secondary" : "ghost"}
                  aria-pressed={showCutHeatmap}
                  aria-label="Toggle S(k, f) heatmap"
                  onClick={() => dispersionModuleStore.patchState({ showCutHeatmap: !showCutHeatmap })}
                  style={{ minBlockSize: 26 }}
                >
                  Heatmap
                </Button>
                <Button
                  type="button"
                  size="sm"
                  variant={showKittelFmr ? "secondary" : "ghost"}
                  aria-pressed={analyticOverlayEnabled && showKittelFmr}
                  disabled={!analyticOverlayEnabled}
                  aria-label="Toggle Kittel FMR frequency reference line"
                  onClick={() =>
                    dispersionModuleStore.patchState({ showKittelFmr: !showKittelFmr })
                  }
                  style={{ minBlockSize: 26 }}
                >
                  Kittel FMR ({formatScientificNumber(bundle.fKittelGHz, 2, "GHz")})
                </Button>
                <Button
                  type="button"
                  size="sm"
                  variant={showBvReference ? "secondary" : "ghost"}
                  aria-pressed={analyticOverlayEnabled && showBvReference}
                  disabled={!analyticOverlayEnabled}
                  aria-label={`Toggle ${comparisonToggleLabel} comparison branch overlay`}
                  onClick={() =>
                    dispersionModuleStore.patchState({ showBvReference: !showBvReference })
                  }
                  style={{ minBlockSize: 26 }}
                >
                  + {comparisonToggleLabel}
                </Button>
                {bundle.material.waveguideWidthNm != null && bundle.material.waveguideWidthNm > 0 ? (
                  <Button
                    type="button"
                    size="sm"
                    variant={showTransverseSubbands ? "secondary" : "ghost"}
                    aria-pressed={analyticOverlayEnabled && showTransverseSubbands}
                    disabled={!analyticOverlayEnabled}
                    aria-label="Toggle transverse waveguide subbands n_y equals 2 and 4"
                    onClick={() =>
                      dispersionModuleStore.patchState({
                        showTransverseSubbands: !showTransverseSubbands,
                      })
                    }
                    style={{ minBlockSize: 26 }}
                  >
                    + n_y=2,4
                  </Button>
                ) : null}
              </div>
            </div>

            <SkfIntensityHeatmapCanvas
              key={rangeKey}
              bundle={bundle}
              heatmap={activeSkfHeatmap}
              showHeatmap={showCutHeatmap}
              scaleMode={heatmapScale}
              pathKind={relativeTrajectoryAngle !== null ? "angle" : pathKind}
              angleDeg={relativeTrajectoryAngle ?? angleDeg}
              showAnalyticCurve={analyticOverlayEnabled && relativeTrajectoryAngle !== null && pathKind !== "bz"}
              showPssw={analyticOverlayEnabled && showPssw}
              showKittelFmr={analyticOverlayEnabled && showKittelFmr}
              showBvReference={analyticOverlayEnabled && relativeTrajectoryAngle !== null && pathKind !== "bz" && showBvReference}
              showTransverseSubbands={analyticOverlayEnabled && showTransverseSubbands}
              viewRange={viewRange}
              fullRange={fullRange}
              dragMode={dragMode}
              onViewRangeChange={setViewRange}
              onPickKf={(k, f) => { if (showCutHeatmap) pickTrajectoryPoint(k, f); }}
            />

            {/* Compact Sim Ridge SNR Filter bar directly above the 1D Cut comparison plot */}
            <div
              style={{
                display: "flex",
                alignItems: "center",
                justifyContent: "space-between",
                gap: "var(--fm-space-2)",
                flexWrap: "wrap",
                fontSize: "var(--fm-font-size-2xs)",
                color: "var(--fm-text-muted)",
              }}
            >
              <div style={{ display: "flex", alignItems: "center", gap: "var(--fm-space-2)", flexWrap: "wrap" }}>
                <span>Sim Ridge SNR:</span>
                <SegmentedControl<string>
                  aria-label="1D Cut simulated ridge SNR threshold"
                  columns={4}
                  options={[
                    { label: "Off", value: "off" },
                    { label: "−40 dB", value: "-40" },
                    { label: "−30 dB", value: "-30" },
                    { label: "−20 dB", value: "-20" },
                  ]}
                  value={ridgeSnrThresholdDb === null ? "off" : String(ridgeSnrThresholdDb)}
                  onValueChange={(next) =>
                    dispersionModuleStore.patchState({
                      ridgeSnrThresholdDb: next === "off" ? null : Number(next),
                    })
                  }
                />
              </div>
              {filteredRidge ? (
                <span style={{ fontVariantNumeric: "tabular-nums" }}>
                  {displayedRidgePoints.length} / {filteredRidge.totalColumns} ridge pts
                  {filteredRidge.artifactFreqsGHz.length > 0
                    ? ` · masked ${formatScientificNumber(filteredRidge.artifactFreqsGHz[0]!, 1, "GHz")} cutoff`
                    : ""}
                </span>
              ) : null}
            </div>
          </div>
        ) : null}
        {!showCut && displayedRidgePoints.length === 0 && (
          <p className="fm-analysis-plots__physical-context">No visible cut or ridge points.</p>
        )}
        <ScientificEChart
          ariaLabel="1D dispersion relation f(k) and group velocity |v_g(k)| chart"
          height={244}
          optionBuilder={optionBuilder}
          onPointSelect={handlePointSelect}
        />
      </div>

      {showCut && <footer
        className="fm-analysis-plots__physical-context"
        style={{ fontVariantNumeric: "tabular-nums" }}
      >
        {analyticOverlayEnabled && (
          <span>Model f₀ · {formatScientificNumber(bundle.fKittelGHz, 2, "GHz")}</span>
        )}
        <span>
          Peak |<em style={{ fontFamily: "var(--fm-font-symbol)" }}>v</em>_g|:{" "}
          {formatScientificNumber(maxVg, 2, "km/s")}
        </span>
        {bundle.isAnalyticModel && (
          <span>Model L_dec · {formatScientificNumber(maxLdec, 2, "μm")}</span>
        )}
        <span>
          Marks: {path.highSymmetryLabels.map((m) => m.label).join(" · ")}
        </span>
      </footer>}
    </section>
  );
}

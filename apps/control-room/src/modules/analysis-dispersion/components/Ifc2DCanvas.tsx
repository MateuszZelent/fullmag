"use client";

import {
  useEffect,
  useRef,
  useState,
  type JSX,
  type KeyboardEvent,
  type MouseEvent,
} from "react";

import { analysisContextStore } from "@/kernel/analysis";
import { resolveScientificChartPalette } from "@/shared/charts/ScientificEChart";
import { evalGridGradAndVg } from "@/shared/domain/analysis/magnonicsPhysics";
import { Badge } from "@/shared/ui/Badge";
import { Switch } from "@/shared/ui/Switch";
import {
  formatScientificNumber,
  handleDispersionPointPick,
  type ResolvedDispersionBundle,
} from "../dispersionModel";
import { dispersionModuleStore, useDispersionSelector } from "../dispersionStore";

export interface Ifc2DCanvasProps {
  readonly bundle: ResolvedDispersionBundle;
}

/**
 * Zoomed 2D Iso-Frequency Contour (IFC) panel:
 * - Marching Squares IFC contours + highlighted f_0 contour
 * - Group velocity v_g arrows via evalDispersionGradAndVg (smooth across k=0, no cusp dip)
 * - Automatic caustic detector (kappa_IFC = 0 loci, +/- theta_c ray cone, focusing gain, walk-off psi)
 * - DMI non-reciprocity Delta f(k) & f(-k) ghost contour
 * - 0 WebGL contexts, flat Canvas2D rendering using resolved theme tokens only
 */
export function Ifc2DCanvas({ bundle }: Ifc2DCanvasProps): JSX.Element {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const hostRef = useRef<HTMLDivElement | null>(null);
  const [size, setSize] = useState<{ w: number; h: number }>({ w: 360, h: 320 });

  const showVgArrows = useDispersionSelector((s) => s.showVgArrows);
  const showCaustics = useDispersionSelector((s) => s.showCaustics);
  const showDmiGhost = useDispersionSelector((s) => s.showDmiGhost);
  const selectedPoint = useDispersionSelector((s) => s.selectedPoint);

  useEffect(() => {
    const host = hostRef.current;
    if (!host || typeof ResizeObserver !== "function") return;
    const observer = new ResizeObserver((entries) => {
      const rect = entries[0]?.contentRect;
      if (!rect) return;
      const w = Math.max(220, Math.round(rect.width));
      const h = Math.max(220, Math.round(rect.height));
      setSize((prev) => (prev.w === w && prev.h === h ? prev : { w, h }));
    });
    observer.observe(host);
    return () => observer.disconnect();
  }, []);

  const pad = { left: 54, right: 16, top: 16, bottom: 34 };
  const plotW = Math.max(40, size.w - pad.left - pad.right);
  const plotH = Math.max(40, size.h - pad.top - pad.bottom);

  const grid = bundle.ifcGrid;
  const kzSpan = Math.max(1e-6, grid.kzMaxRadPerUm - grid.kzMinRadPerUm);
  const kySpan = Math.max(1e-6, grid.kyMaxRadPerUm - grid.kyMinRadPerUm);
  const scaleX = plotW / kzSpan;
  const scaleY = plotH / kySpan;

  useEffect(() => {
    const toCanvasX = (kz: number) =>
      pad.left + ((kz - grid.kzMinRadPerUm) / kzSpan) * plotW;
    const toCanvasY = (ky: number) =>
      pad.top + (1 - (ky - grid.kyMinRadPerUm) / kySpan) * plotH;
    const canvas = canvasRef.current;
    if (!canvas) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    const dpr = typeof window !== "undefined" ? Math.min(2, window.devicePixelRatio || 1) : 1;
    canvas.width = Math.round(size.w * dpr);
    canvas.height = Math.round(size.h * dpr);
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);

    const palette = resolveScientificChartPalette(canvas);
    const accentMauve = palette.series[4] ?? palette.accent;
    const tealTone = palette.series[1] ?? palette.live;
    const peachTone = palette.series[3] ?? palette.warning;
    const skyTone = palette.series[7] ?? palette.info;

    ctx.fillStyle = palette.panelBackground;
    ctx.fillRect(0, 0, size.w, size.h);

    if (!bundle.analyticVisible && bundle.isAnalyticModel) {
      ctx.fillStyle = palette.textMuted;
      ctx.font = `12px ${palette.fontFamily}`;
      ctx.textAlign = "center";
      ctx.fillText("ANALYTIC MODEL IFC hidden", size.w * 0.5, size.h * 0.5);
      return;
    }

    // Plot frame & zero crosshairs
    ctx.strokeStyle = palette.borderSubtle;
    ctx.lineWidth = 1;
    ctx.strokeRect(pad.left, pad.top, plotW, plotH);

    // Clip contours, v_g arrows, caustic cones, and markers cleanly inside plot frame
    ctx.save();
    ctx.beginPath();
    ctx.rect(pad.left, pad.top, plotW, plotH);
    ctx.clip();

    const zeroX = toCanvasX(0);
    const zeroY = toCanvasY(0);
    ctx.setLineDash([3, 3]);
    ctx.beginPath();
    if (zeroX >= pad.left && zeroX <= pad.left + plotW) {
      ctx.moveTo(zeroX, pad.top);
      ctx.lineTo(zeroX, pad.top + plotH);
    }
    if (zeroY >= pad.top && zeroY <= pad.top + plotH) {
      ctx.moveTo(pad.left, zeroY);
      ctx.lineTo(pad.left + plotW, zeroY);
    }
    ctx.stroke();
    ctx.setLineDash([]);

    // 1. Background iso-frequency contours
    for (const contour of bundle.contours) {
      ctx.beginPath();
      ctx.strokeStyle = palette.borderControl;
      ctx.globalAlpha = 0.45;
      ctx.lineWidth = 0.9;
      for (const seg of contour.segments) {
        ctx.moveTo(toCanvasX(seg.a[0]), toCanvasY(seg.a[1]));
        ctx.lineTo(toCanvasX(seg.b[0]), toCanvasY(seg.b[1]));
      }
      ctx.stroke();
    }
    ctx.globalAlpha = 1;

    // 2. DMI non-reciprocity ghost contour f(-k) = f_0 when DMI shift is non-zero
    if (showDmiGhost && bundle.nonReciprocity.maxAbsShiftGHz > 1e-3) {
      ctx.beginPath();
      ctx.strokeStyle = skyTone;
      ctx.setLineDash([4, 3]);
      ctx.lineWidth = 1.4;
      for (const seg of bundle.activeF0Contour.segments) {
        ctx.moveTo(toCanvasX(-seg.a[0]), toCanvasY(-seg.a[1]));
        ctx.lineTo(toCanvasX(-seg.b[0]), toCanvasY(-seg.b[1]));
      }
      ctx.stroke();
      ctx.setLineDash([]);
    }

    // 3. Active f_0 IFC contour
    ctx.beginPath();
    ctx.strokeStyle = accentMauve;
    ctx.lineWidth = 2.1;
    for (const seg of bundle.activeF0Contour.segments) {
      ctx.moveTo(toCanvasX(seg.a[0]), toCanvasY(seg.a[1]));
      ctx.lineTo(toCanvasX(seg.b[0]), toCanvasY(seg.b[1]));
    }
    ctx.stroke();

    // 4. Group velocity v_g arrows sampled along active f_0 contour:
    // Project normal to the displayed IFC contour (vgZ/scaleX, -vgY/scaleY) so arrows remain
    // geometrically orthogonal to iso-frequency curves even when kzSpan != kySpan.
    if (showVgArrows && bundle.activeF0Contour.segments.length > 0) {
      const segs = bundle.activeF0Contour.segments;
      const stride = Math.max(1, Math.floor(segs.length / 18));
      ctx.strokeStyle = tealTone;
      ctx.fillStyle = tealTone;
      ctx.lineWidth = 1.3;
      for (let i = 0; i < segs.length; i += stride) {
        const seg = segs[i]!;
        const kz = 0.5 * (seg.a[0] + seg.b[0]);
        const ky = 0.5 * (seg.a[1] + seg.b[1]);
        const grad = evalGridGradAndVg(grid, kz, ky);
        if (!Number.isFinite(grad.vgMagKmPerS) || grad.vgMagKmPerS < 0.05) continue;
        const nx = grad.vgZKmPerS / scaleX;
        const ny = -grad.vgYKmPerS / scaleY;
        const nMag = Math.hypot(nx, ny);
        if (nMag < 1e-12) continue;
        const ux = nx / nMag;
        const uy = ny / nMag;
        const len = Math.min(22, 10 + grad.vgMagKmPerS * 1.4);
        const sx = toCanvasX(kz);
        const sy = toCanvasY(ky);
        const ex = sx + ux * len;
        const ey = sy + uy * len;
        ctx.beginPath();
        ctx.moveTo(sx, sy);
        ctx.lineTo(ex, ey);
        ctx.stroke();
        // Arrowhead
        const head = 4.5;
        const ang = Math.atan2(ey - sy, ex - sx);
        ctx.beginPath();
        ctx.moveTo(ex, ey);
        ctx.lineTo(ex - head * Math.cos(ang - 0.5), ey - head * Math.sin(ang - 0.5));
        ctx.lineTo(ex - head * Math.cos(ang + 0.5), ey - head * Math.sin(ang + 0.5));
        ctx.closePath();
        ctx.fill();
      }
    }

    // 5. Automatic caustic loci (kappa_IFC = 0) & +/- theta_c ray cone (aspect-projected)
    if (showCaustics && !bundle.caustics.isIsotropic && bundle.caustics.inflections.length > 0) {
      if (bundle.caustics.meanConeHalfAngleDeg != null) {
        const thetaRad = (bundle.caustics.meanConeHalfAngleDeg * Math.PI) / 180;
        const rayLen = Math.hypot(plotW, plotH) * 0.45;
        ctx.strokeStyle = peachTone;
        ctx.globalAlpha = 0.48;
        ctx.setLineDash([4, 4]);
        ctx.lineWidth = 1.2;
        for (const sign of [-1, 1]) {
          const rx = Math.cos(sign * thetaRad) / scaleX;
          const ry = -Math.sin(sign * thetaRad) / scaleY;
          const rMag = Math.hypot(rx, ry) || 1;
          const dx = (rx / rMag) * rayLen;
          const dy = (ry / rMag) * rayLen;
          ctx.beginPath();
          ctx.moveTo(zeroX - dx, zeroY - dy);
          ctx.lineTo(zeroX + dx, zeroY + dy);
          ctx.stroke();
        }
        ctx.setLineDash([]);
        ctx.globalAlpha = 1;
      }

      for (const pt of bundle.caustics.inflections) {
        const cx = toCanvasX(pt.kzRadPerUm);
        const cy = toCanvasY(pt.kyRadPerUm);
        ctx.beginPath();
        ctx.arc(cx, cy, 4.4, 0, Math.PI * 2);
        ctx.fillStyle = peachTone;
        ctx.fill();
        ctx.strokeStyle = palette.background;
        ctx.lineWidth = 1.3;
        ctx.stroke();
      }
    }

    // 6. Selected k* marker
    if (selectedPoint) {
      const mx = toCanvasX(selectedPoint.kzRadPerUm);
      const my = toCanvasY(selectedPoint.kyRadPerUm);
      if (mx >= pad.left && mx <= pad.left + plotW && my >= pad.top && my <= pad.top + plotH) {
        ctx.beginPath();
        ctx.arc(mx, my, 5.2, 0, Math.PI * 2);
        ctx.fillStyle = palette.warning;
        ctx.fill();
        ctx.strokeStyle = palette.background;
        ctx.lineWidth = 1.6;
        ctx.stroke();
      }
    }

    ctx.restore();

    // Axis tick labels
    ctx.fillStyle = palette.textMuted;
    ctx.font = `11px ${palette.fontFamily}`;
    ctx.textAlign = "center";
    ctx.fillText(formatScientificNumber(grid.kzMinRadPerUm, 1), pad.left, size.h - 14);
    ctx.fillText("0", zeroX, size.h - 14);
    ctx.fillText(formatScientificNumber(grid.kzMaxRadPerUm, 1), pad.left + plotW, size.h - 14);
    ctx.font = `italic 11px ${palette.symbolFontFamily}`;
    ctx.fillText("k_z (rad/μm)", pad.left + plotW * 0.5, size.h - 3);

    // Rotated Y-axis label k_y (rad/μm)
    ctx.save();
    ctx.translate(12, pad.top + plotH * 0.5);
    ctx.rotate(-Math.PI / 2);
    ctx.textAlign = "center";
    ctx.font = `italic 11px ${palette.symbolFontFamily}`;
    ctx.fillStyle = palette.textMuted;
    ctx.fillText("k_y (rad/μm)", 0, 0);
    ctx.restore();

    ctx.textAlign = "right";
    ctx.font = `11px ${palette.fontFamily}`;
    ctx.fillText(formatScientificNumber(grid.kyMaxRadPerUm, 1), pad.left - 5, pad.top + 8);
    ctx.fillText("0", pad.left - 5, zeroY + 4);
    ctx.fillText(formatScientificNumber(grid.kyMinRadPerUm, 1), pad.left - 5, pad.top + plotH);
  }, [bundle, grid, kySpan, kzSpan, pad.bottom, pad.left, pad.right, pad.top, plotH, plotW, scaleX, scaleY, selectedPoint, showCaustics, showDmiGhost, showVgArrows, size.h, size.w]);

  const handleClick = (event: MouseEvent<HTMLCanvasElement>) => {
    const rect = event.currentTarget.getBoundingClientRect();
    const px = event.clientX - rect.left;
    const py = event.clientY - rect.top;
    if (px < pad.left || px > pad.left + plotW || py < pad.top || py > pad.top + plotH) {
      return;
    }
    const u = Math.max(0, Math.min(1, (px - pad.left) / plotW));
    const v = Math.max(0, Math.min(1, 1 - (py - pad.top) / plotH));
    const kz = grid.kzMinRadPerUm + u * kzSpan;
    const ky = grid.kyMinRadPerUm + v * kySpan;
    const picked = handleDispersionPointPick(kz, ky, bundle, analysisContextStore);
    dispersionModuleStore.setSelectedPoint(picked.selectedPoint);
  };

  const handleKeyDown = (event: KeyboardEvent<HTMLCanvasElement>) => {
    const stepDiv = event.shiftKey ? 5 : 20;
    const stepKz = kzSpan / stepDiv;
    const stepKy = kySpan / stepDiv;
    const curKz = selectedPoint?.kzRadPerUm ?? 0.5 * (grid.kzMinRadPerUm + grid.kzMaxRadPerUm);
    const curKy = selectedPoint?.kyRadPerUm ?? 0.5 * (grid.kyMinRadPerUm + grid.kyMaxRadPerUm);
    let nextKz = curKz;
    let nextKy = curKy;

    if (event.key === "ArrowRight") {
      nextKz = Math.min(grid.kzMaxRadPerUm, curKz + stepKz);
    } else if (event.key === "ArrowLeft") {
      nextKz = Math.max(grid.kzMinRadPerUm, curKz - stepKz);
    } else if (event.key === "ArrowUp") {
      nextKy = Math.min(grid.kyMaxRadPerUm, curKy + stepKy);
    } else if (event.key === "ArrowDown") {
      nextKy = Math.max(grid.kyMinRadPerUm, curKy - stepKy);
    } else if (event.key === "Home") {
      nextKz = 0;
      nextKy = 0;
    } else if (event.key === "Enter" || event.key === " ") {
      // Pick current cursor position
    } else if (event.key === "Escape") {
      event.preventDefault();
      dispersionModuleStore.setSelectedPoint(null);
      return;
    } else {
      return;
    }

    event.preventDefault();
    const picked = handleDispersionPointPick(nextKz, nextKy, bundle, analysisContextStore);
    dispersionModuleStore.setSelectedPoint(picked.selectedPoint);
  };

  const primaryCaustic = bundle.caustics.inflections[0] ?? null;

  return (
    <section
      className="fm-analysis-plots__panel"
      aria-label="2D Iso-Frequency Contours and Caustics"
      style={{ display: "flex", flexDirection: "column", minInlineSize: 0 }}
    >
      <header className="fm-analysis-plots__header">
        <div style={{ display: "flex", alignItems: "center", gap: "var(--fm-space-2)", minInlineSize: 0 }}>
          <h3>
            2D IFC &amp; Caustics (
            <span style={{ fontFamily: "var(--fm-font-symbol)", fontStyle: "italic" }}>
              κ_IFC = 0
            </span>
            )
          </h3>
          {bundle.isAnalyticModel && <Badge variant="warning">ANALYTIC MODEL</Badge>}
        </div>
        <div style={{ display: "flex", alignItems: "center", gap: "var(--fm-space-2)", fontSize: "var(--fm-font-size-xs)" }}>
          <label style={{ display: "inline-flex", alignItems: "center", gap: "var(--fm-space-1)" }}>
            <Switch
              checked={showVgArrows}
              onCheckedChange={(v) => dispersionModuleStore.patchState({ showVgArrows: v })}
              aria-label="Toggle group velocity arrows"
            />
            <span>v_g</span>
          </label>
          <label style={{ display: "inline-flex", alignItems: "center", gap: "var(--fm-space-1)" }}>
            <Switch
              checked={showCaustics}
              onCheckedChange={(v) => dispersionModuleStore.patchState({ showCaustics: v })}
              aria-label="Toggle caustic markers"
            />
            <span>Caustics</span>
          </label>
        </div>
      </header>

      <div
        ref={hostRef}
        style={{ position: "relative", minHeight: 280, flex: "1 1 auto", minInlineSize: 0 }}
      >
        <canvas
          ref={canvasRef}
          tabIndex={0}
          role="application"
          aria-roledescription="interactive 2D iso-frequency contour map"
          onClick={handleClick}
          onKeyDown={handleKeyDown}
          style={{ width: "100%", height: "100%", display: "block", cursor: "crosshair" }}
          aria-label="Interactive 2D iso-frequency contour canvas (use Arrow keys to pick wavevector k_z, k_y, Home to center, Escape to clear)"
        />
      </div>

      <footer
        className="fm-analysis-plots__physical-context"
        style={{ fontVariantNumeric: "tabular-nums" }}
      >
        <span>
          Caustics:{" "}
          {bundle.caustics.meanConeHalfAngleDeg != null
            ? `±${formatScientificNumber(bundle.caustics.meanConeHalfAngleDeg, 1, "°")} · Gain ${formatScientificNumber(bundle.caustics.maxFocusingGain, 1)}×`
            : "Isotropic (none)"}
        </span>
        <span>
          Walk-off <em style={{ fontFamily: "var(--fm-font-symbol)" }}>ψ</em>:{" "}
          {primaryCaustic
            ? formatScientificNumber(primaryCaustic.walkoffAngleDeg, 1, "°")
            : selectedPoint
              ? formatScientificNumber(selectedPoint.grad.walkoffDeg, 1, "°")
              : "0.0°"}
        </span>
        <span>
          DMI max |Δ<em style={{ fontFamily: "var(--fm-font-symbol)" }}>f</em>|:{" "}
          {formatScientificNumber(bundle.nonReciprocity.maxAbsShiftGHz, 3, "GHz")}
        </span>
      </footer>
    </section>
  );
}

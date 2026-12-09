"use client";

import {
  useEffect,
  useMemo,
  useRef,
  useState,
  type JSX,
  type KeyboardEvent,
  type MouseEvent,
} from "react";
import { Camera } from "lucide-react";

import { useAnalysisContextStore } from "@/kernel/analysis";
import { resolveScientificChartPalette } from "@/shared/charts/ScientificEChart";
import { useThemeRevision } from "@/shared/charts/useThemeRevision";
import {
  Plot3DExportDialog,
  type Plot3DExportDialogPngConfig,
} from "@/shared/export-3d/Plot3DExportDialog";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { Switch } from "@/shared/ui/Switch";
import {
  exportIfc2DPngFile,
  renderIfc2DToContext,
  suggestedDispersionFilenameStem,
} from "../dispersionExport";
import {
  formatScientificNumber,
  handleDispersionPointPick,
  type ResolvedDispersionBundle,
} from "../dispersionModel";
import { dispersionModuleStore, useDispersionSelector } from "../dispersionStore";

export interface Ifc2DCanvasProps {
  readonly bundle: ResolvedDispersionBundle;
  readonly analyticBadgeLabel?: string | null;
}

/**
 * Zoomed 2D Iso-Frequency Contour (IFC) panel:
 * - Marching Squares IFC contours + highlighted f_0 contour
 * - Group velocity v_g arrows via evalDispersionGradAndVg (smooth across k=0, no cusp dip)
 * - Automatic caustic detector (kappa_IFC = 0 loci, +/- theta_c ray cone, focusing gain, walk-off psi)
 * - DMI non-reciprocity Delta f(k) & f(-k) ghost contour
 * - High-DPI PNG export (1×/2×/4×, viewport/transparent)
 */
export function Ifc2DCanvas({
  bundle,
  analyticBadgeLabel,
}: Ifc2DCanvasProps): JSX.Element {
  const analysisContext = useAnalysisContextStore();
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const hostRef = useRef<HTMLDivElement | null>(null);
  const themeRevision = useThemeRevision();
  const [size, setSize] = useState<{ w: number; h: number }>({ w: 360, h: 320 });

  const showHeatmap = useDispersionSelector((s) => s.showIfcHeatmap);
  const showContours = useDispersionSelector((s) => s.showIfcContours);
  const showVgArrows = useDispersionSelector((s) => s.showVgArrows);
  const showCaustics = useDispersionSelector((s) => s.showCaustics);
  const showDmiGhost = useDispersionSelector((s) => s.showDmiGhost);
  const selectedPoint = useDispersionSelector((s) => s.selectedPoint);
  const exportDialog = useDispersionSelector((s) => s.exportDialog);

  const exportDialogOpen = exportDialog?.target === "ifc-2d";

  useEffect(() => {
    const host = hostRef.current;
    if (!host || typeof ResizeObserver !== "function") return;
    const observer = new ResizeObserver((entries) => {
      const rect = entries[0]?.contentRect;
      if (!rect || rect.width <= 0 || rect.height <= 0) return;
      const w = Math.round(rect.width);
      const h = Math.round(rect.height);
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

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    const dpr = typeof window !== "undefined" ? Math.min(2, window.devicePixelRatio || 1) : 1;
    canvas.width = Math.round(size.w * dpr);
    canvas.height = Math.round(size.h * dpr);
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);

    const palette = resolveScientificChartPalette(canvas);
    renderIfc2DToContext(ctx, bundle, size.w, size.h, palette, {
      background: "view",
      showHeatmap,
      showContours,
      showVgArrows,
      showCaustics,
      showDmiGhost,
      selectedPoint,
      includeAnnotations: true,
    });
  }, [bundle, selectedPoint, showCaustics, showContours, showDmiGhost, showHeatmap, showVgArrows, size.h, size.w, themeRevision]);

  const pngConfig = useMemo<Plot3DExportDialogPngConfig>(
    () => ({
      annotationsLabel: "Include k_z / k_y axes and ticks",
      onExportPng: async (pngOptions) => {
        await exportIfc2DPngFile({
          bundle,
          cssWidth: size.w,
          cssHeight: size.h,
          showHeatmap,
          showContours,
          showVgArrows,
          showCaustics,
          showDmiGhost,
          selectedPoint,
          themeAnchor: canvasRef.current,
          pngOptions,
        });
      },
    }),
    [bundle, selectedPoint, showCaustics, showContours, showDmiGhost, showHeatmap, showVgArrows, size.h, size.w],
  );

  const showIfc = bundle.analyticVisible || bundle.hasSimulated2DGrid;

  const handleClick = (event: MouseEvent<HTMLCanvasElement>) => {
    if (!showIfc || !showContours) return;
    const rect = event.currentTarget.getBoundingClientRect();
    const px = rect.width > 0 ? ((event.clientX - rect.left) / rect.width) * size.w : 0;
    const py = rect.height > 0 ? ((event.clientY - rect.top) / rect.height) * size.h : 0;
    if (px < pad.left || px > pad.left + plotW || py < pad.top || py > pad.top + plotH) {
      return;
    }
    const u = Math.max(0, Math.min(1, (px - pad.left) / plotW));
    const v = Math.max(0, Math.min(1, 1 - (py - pad.top) / plotH));
    const kz = grid.kzMinRadPerUm + u * kzSpan;
    const ky = grid.kyMinRadPerUm + v * kySpan;
    const picked = handleDispersionPointPick(kz, ky, bundle, analysisContext);
    dispersionModuleStore.setSelectedPoint(picked.selectedPoint);
  };

  const handleKeyDown = (event: KeyboardEvent<HTMLCanvasElement>) => {
    if (!showIfc || !showContours) return;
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
    const picked = handleDispersionPointPick(nextKz, nextKy, bundle, analysisContext);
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
          {bundle.isAnalyticModel && bundle.analyticVisible && (
            <Badge variant="warning">
              {analyticBadgeLabel ?? "ANALYTIC MODEL"}
            </Badge>
          )}
        </div>
        <div style={{ display: "flex", alignItems: "center", flexWrap: "wrap", gap: "var(--fm-space-2)", fontSize: "var(--fm-font-size-xs)" }}>
          {bundle.simulatedIfcSliceValues && (
            <Button
              size="sm"
              variant={showHeatmap ? "secondary" : "ghost"}
              aria-pressed={showHeatmap}
              onClick={() => dispersionModuleStore.patchState({ showIfcHeatmap: !showHeatmap })}
            >
              Heatmap
            </Button>
          )}
          <Button
            size="sm"
            disabled={!showIfc}
            variant={showContours ? "secondary" : "ghost"}
            aria-pressed={showIfc && showContours}
            onClick={() => dispersionModuleStore.patchState({ showIfcContours: !showContours })}
          >
            Contours
          </Button>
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
          <Button
            aria-label="Export 2D IFC as PNG"
            onClick={() => dispersionModuleStore.openExportDialog("ifc-2d", "png")}
            size="sm"
            title="Export 2D IFC as PNG"
            variant="ghost"
          >
            <Camera aria-hidden="true" size={13} />
            <span>PNG</span>
          </Button>
        </div>
      </header>

      <div
        ref={hostRef}
        style={{
          position: "relative",
          height: "clamp(250px, 38vh, 360px)",
          flex: "0 0 auto",
          minInlineSize: 0,
          overflow: "hidden",
        }}
      >
        <canvas
          ref={canvasRef}
          tabIndex={0}
          role="application"
          aria-roledescription="interactive 2D iso-frequency contour map"
          onClick={handleClick}
          onKeyDown={handleKeyDown}
          style={{
            position: "absolute",
            inset: 0,
            width: "100%",
            height: "100%",
            display: "block",
            cursor: "crosshair",
          }}
          aria-label="Interactive 2D iso-frequency contour canvas (use Arrow keys to pick wavevector k_z, k_y, Home to center, Escape to clear)"
        />
      </div>

      {showIfc && <footer
        className="fm-analysis-plots__physical-context"
        style={{ fontVariantNumeric: "tabular-nums" }}
      >
        {showHeatmap && bundle.simulatedIfcSliceValues && (
          <span>
            Heatmap · {bundle.simulatedIfcSliceFrequencyGHz === null
              ? "frequency unavailable"
              : formatScientificNumber(bundle.simulatedIfcSliceFrequencyGHz, 3, "GHz")}
          </span>
        )}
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
      </footer>}

      {exportDialogOpen ? (
        <Plot3DExportDialog
          description={`2D Iso-Frequency Contours f₀ = ${formatScientificNumber(bundle.defaultF0GHz, 2, "GHz")}`}
          initialMode="png"
          onOpenChange={(open) => {
            if (!open) dispersionModuleStore.closeExportDialog();
          }}
          open
          pngConfig={pngConfig}
          suggestedFilenameStem={suggestedDispersionFilenameStem(bundle, "ifc-2d")}
          title="Export 2D IFC PNG"
        />
      ) : null}
    </section>
  );
}

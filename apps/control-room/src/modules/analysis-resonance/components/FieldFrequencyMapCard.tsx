"use client";

import {
  useCallback,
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
import { minMaxFinite, resolveScientificChartPalette } from "@/shared/charts/ScientificEChart";
import { useThemeRevision } from "@/shared/charts/useThemeRevision";
import {
  canvasToPngBlob,
  downloadBlob,
  resolvePlotPngDimensions,
  resolvePlotPngFilename,
  sanitizeExportFilenameStem,
  type PlotPngBackground,
} from "@/shared/export-3d";
import {
  Plot3DExportDialog,
  type Plot3DExportDialogPngConfig,
} from "@/shared/export-3d/Plot3DExportDialog";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";
import {
  buildFieldMapPixels,
  computeFieldMapColumnBoundsPx,
  formatResonanceNumber,
  handleFieldMapPointPick,
  type FieldMapDisplayMode,
  type ResolvedResonanceBundle,
} from "../resonanceModel";
import { resonanceModuleStore, useResonanceSelector } from "../resonanceStore";

export interface FieldFrequencyMapCardProps {
  readonly bundle: ResolvedResonanceBundle;
}

const DISPLAY_OPTIONS: readonly { label: string; value: FieldMapDisplayMode }[] = [
  { label: "P(H₀, f)", value: "power" },
  { label: "dP/dH (Lock-in)", value: "lockin_dpdh" },
];

/**
 * Clickable & keyboard-accessible 2D Sweep-Frequency heatmap `P(H₀, f)` / `P(param, f)` / lock-in `dP/dH`:
 * - Consumes `fmr_field_map` or `folder_sweep_map` from `derivedDatasetRegistry`
 * - Places irregularly spaced sweep columns at their exact physical coordinates
 * - Disables Kittel, Gilbert, and `dP/dH` cleanly for non-magnetic sweeps (e.g. temperature)
 * - Pure Canvas2D ImageData numeric LUT rendering (0 WebGL, flat theme tokens only)
 */
export function FieldFrequencyMapCard({ bundle }: FieldFrequencyMapCardProps): JSX.Element {
  const analysisContext = useAnalysisContextStore();
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const hostRef = useRef<HTMLDivElement | null>(null);
  const themeRevision = useThemeRevision();
  const [size, setSize] = useState<{ w: number; h: number }>({ w: 420, h: 255 });
  const [exportPngOpen, setExportPngOpen] = useState(false);

  const requestedFieldMapMode = useResonanceSelector((s) => s.fieldMapMode);
  const selectedFieldT = useResonanceSelector((s) => s.selectedFieldT);
  const selectedParamDisplay = useResonanceSelector((s) => s.selectedParamDisplay);
  const selectedFreqGHz = useResonanceSelector((s) => s.selectedFreqGHz);

  const map = bundle.fieldMap;
  const effectiveMode: FieldMapDisplayMode =
    map.isMagneticFieldAxis && map.hasValidLockIn ? requestedFieldMapMode : "power";

  useEffect(() => {
    const host = hostRef.current;
    if (!host || typeof ResizeObserver !== "function") return;
    const observer = new ResizeObserver((entries) => {
      const rect = entries[0]?.contentRect;
      if (!rect) return;
      const w = Math.max(220, Math.round(rect.width));
      const h = Math.max(200, Math.round(rect.height));
      setSize((prev) => (prev.w === w && prev.h === h ? prev : { w, h }));
    });
    observer.observe(host);
    return () => observer.disconnect();
  }, []);

  const pad = { left: 50, right: 16, top: 14, bottom: 34 };
  const plotW = Math.max(40, size.w - pad.left - pad.right);
  const plotH = Math.max(40, size.h - pad.top - pad.bottom);

  const xExtrema = minMaxFinite(map.paramAxisDisplay);
  const fExtrema = minMaxFinite(map.freqsGHz);
  const xMin = xExtrema?.min ?? 0;
  const xMax = Math.max(xMin + 1e-6, xExtrema?.max ?? 400);
  const fMin = fExtrema?.min ?? 0;
  const fMax = Math.max(fMin + 0.1, fExtrema?.max ?? 20);

  const pixels = useMemo(
    () => buildFieldMapPixels(map, effectiveMode),
    [effectiveMode, map],
  );

  const columnBounds = useMemo(
    () => computeFieldMapColumnBoundsPx(map.paramAxisDisplay, pad.left, plotW),
    [map.paramAxisDisplay, pad.left, plotW],
  );

  const activeSelectedXDisplay = useMemo(() => {
    if (selectedParamDisplay != null && Number.isFinite(selectedParamDisplay)) {
      return selectedParamDisplay;
    }
    if (
      selectedFieldT != null &&
      Number.isFinite(selectedFieldT) &&
      map.isMagneticFieldAxis &&
      Number.isFinite(map.displayScaleFromT)
    ) {
      return selectedFieldT * map.displayScaleFromT;
    }
    return null;
  }, [map.displayScaleFromT, map.isMagneticFieldAxis, selectedFieldT, selectedParamDisplay]);

  const drawFieldMap = useCallback(
    (
      ctx: CanvasRenderingContext2D,
      paletteSource: Element | null,
      options: { background: PlotPngBackground; includeAnnotations: boolean },
    ) => {
      const toCanvasXDisplay = (xVal: number) =>
        pad.left + ((xVal - xMin) / (xMax - xMin)) * plotW;
      const toCanvasXFromT = (hT: number) =>
        toCanvasXDisplay(
          Number.isFinite(map.displayScaleFromT) ? hT * map.displayScaleFromT : hT,
        );
      const toCanvasY = (fGHz: number) => pad.top + (1 - (fGHz - fMin) / (fMax - fMin)) * plotH;

      const palette = resolveScientificChartPalette(paletteSource);
      const accentMauve = palette.series[4] ?? palette.accent;
      const tealTone = palette.series[1] ?? palette.live;
      const warningTone = palette.warning;

      ctx.clearRect(0, 0, size.w, size.h);
      if (options.background !== "transparent") {
        ctx.fillStyle = palette.panelBackground;
        ctx.fillRect(0, 0, size.w, size.h);
      }

      // Draw rasterized heatmap column-by-column at physical Voronoi cell intervals
      ctx.save();
      ctx.beginPath();
      ctx.rect(pad.left, pad.top, plotW, plotH);
      ctx.clip();

      if (typeof document !== "undefined" && pixels.width > 0 && pixels.height > 0) {
        const offscreen = document.createElement("canvas");
        offscreen.width = pixels.width;
        offscreen.height = pixels.height;
        const octx = offscreen.getContext("2d");
        if (octx) {
          const img = octx.createImageData(pixels.width, pixels.height);
          img.data.set(pixels.rgba);
          octx.putImageData(img, 0, 0);
          const cellH = pixels.height > 1 ? plotH / (pixels.height - 1) : plotH;
          const yTop = pad.top - cellH * 0.5;
          const yDrawH = plotH + cellH;

          ctx.imageSmoothingEnabled = pixels.width >= 32;
          for (let r = 0; r < pixels.width; r++) {
            const bounds = columnBounds[r];
            if (!bounds) continue;
            const colW = Math.max(1, bounds.pxHi - bounds.pxLo);
            ctx.drawImage(offscreen, r, 0, 1, pixels.height, bounds.pxLo, yTop, colW, yDrawH);
          }
        }
      }

      if (options.includeAnnotations) {
        // 1. Decision 2B ANALYTIC MODEL Kittel curve overlay (magnetic-field sweeps only)
        if (
          map.isMagneticFieldAxis &&
          bundle.analyticOverlayVisible &&
          bundle.analyticKittelFieldsT.length >= 2
        ) {
          ctx.save();
          ctx.beginPath();
          ctx.strokeStyle = warningTone;
          ctx.setLineDash([5, 3]);
          ctx.lineWidth = 1.8;
          for (let i = 0; i < bundle.analyticKittelFieldsT.length; i++) {
            const x = toCanvasXFromT(bundle.analyticKittelFieldsT[i]!);
            const y = toCanvasY(bundle.analyticKittelFreqsGHz[i]!);
            if (i === 0) ctx.moveTo(x, y);
            else ctx.lineTo(x, y);
          }
          ctx.stroke();

          if (bundle.analyticKittelPsswGHz) {
            ctx.beginPath();
            ctx.strokeStyle = tealTone;
            ctx.setLineDash([3, 3]);
            ctx.lineWidth = 1.3;
            for (let i = 0; i < bundle.analyticKittelFieldsT.length; i++) {
              const x = toCanvasXFromT(bundle.analyticKittelFieldsT[i]!);
              const y = toCanvasY(bundle.analyticKittelPsswGHz[i]!);
              if (i === 0) ctx.moveTo(x, y);
              else ctx.lineTo(x, y);
            }
            ctx.stroke();
          }
          ctx.restore();
        }

        // 2. Fitted Kittel curve on simulated magnetic-field ridge peaks
        if (map.isMagneticFieldAxis && bundle.kittelFit && map.ridgeFieldsT.length >= 2) {
          ctx.beginPath();
          ctx.strokeStyle = accentMauve;
          ctx.lineWidth = 2.0;
          for (let i = 0; i < map.ridgeFieldsT.length; i++) {
            const x = toCanvasXFromT(map.ridgeFieldsT[i]!);
            const y = toCanvasY(bundle.kittelFit.fittedGHz[i]!);
            if (i === 0) ctx.moveTo(x, y);
            else ctx.lineTo(x, y);
          }
          ctx.stroke();
        }

        // 3. Selected crosshair
        if (activeSelectedXDisplay != null && selectedFreqGHz != null) {
          const sx = toCanvasXDisplay(activeSelectedXDisplay);
          const sy = toCanvasY(selectedFreqGHz);
          if (sx >= pad.left && sx <= pad.left + plotW && sy >= pad.top && sy <= pad.top + plotH) {
            ctx.beginPath();
            ctx.strokeStyle = warningTone;
            ctx.globalAlpha = 0.45;
            ctx.setLineDash([3, 3]);
            ctx.lineWidth = 1;
            ctx.moveTo(sx, pad.top);
            ctx.lineTo(sx, pad.top + plotH);
            ctx.moveTo(pad.left, sy);
            ctx.lineTo(pad.left + plotW, sy);
            ctx.stroke();
            ctx.setLineDash([]);
            ctx.globalAlpha = 1;

            ctx.beginPath();
            ctx.arc(sx, sy, 4.8, 0, Math.PI * 2);
            ctx.fillStyle = warningTone;
            ctx.fill();
            ctx.strokeStyle = palette.background;
            ctx.lineWidth = 1.4;
            ctx.stroke();
          }
        }
      }

      ctx.restore();

      if (!options.includeAnnotations) return;

      ctx.strokeStyle = palette.borderControl;
      ctx.lineWidth = 1;
      ctx.strokeRect(pad.left, pad.top, plotW, plotH);

      // Axis labels directly from physical `paramAxisDisplay` + `sweepParamUnit`
      const xSpan = Math.abs(xMax - xMin);
      const xDecimals = xSpan >= 20 ? 0 : xSpan >= 2 ? 1 : 2;
      ctx.fillStyle = palette.textMuted;
      ctx.font = `11px ${palette.fontFamily}`;
      ctx.textAlign = "center";
      if (!map.isNumericAxis && map.categoryLabels && map.categoryLabels.length > 0) {
        const firstLbl = map.categoryLabels[0] ?? "";
        const midLbl = map.categoryLabels[Math.floor(map.categoryLabels.length / 2)] ?? "";
        const lastLbl = map.categoryLabels[map.categoryLabels.length - 1] ?? "";
        ctx.fillText(firstLbl.slice(0, 12), pad.left, size.h - 15);
        if (map.categoryLabels.length >= 3) {
          ctx.fillText(midLbl.slice(0, 12), pad.left + plotW * 0.5, size.h - 15);
        }
        if (map.categoryLabels.length >= 2) {
          ctx.fillText(lastLbl.slice(0, 12), pad.left + plotW, size.h - 15);
        }
      } else {
        ctx.fillText(formatResonanceNumber(xMin, xDecimals), pad.left, size.h - 15);
        ctx.fillText(
          formatResonanceNumber((xMin + xMax) * 0.5, xDecimals),
          pad.left + plotW * 0.5,
          size.h - 15,
        );
        ctx.fillText(formatResonanceNumber(xMax, xDecimals), pad.left + plotW, size.h - 15);
      }
      ctx.font = `italic 11px ${palette.symbolFontFamily}`;
      ctx.fillText(
        map.sweepParamUnit ? `${map.sweepParamName} (${map.sweepParamUnit})` : map.sweepParamName,
        pad.left + plotW * 0.5,
        size.h - 3,
      );

      // Rotated Y-axis label f (GHz)
      ctx.save();
      ctx.translate(12, pad.top + plotH * 0.5);
      ctx.rotate(-Math.PI / 2);
      ctx.textAlign = "center";
      ctx.font = `italic 11px ${palette.symbolFontFamily}`;
      ctx.fillStyle = palette.textMuted;
      ctx.fillText("f (GHz)", 0, 0);
      ctx.restore();

      ctx.textAlign = "right";
      ctx.font = `11px ${palette.fontFamily}`;
      ctx.fillText(formatResonanceNumber(fMax, 1), pad.left - 6, pad.top + 9);
      ctx.fillText(formatResonanceNumber(0.5 * (fMin + fMax), 1), pad.left - 6, pad.top + plotH * 0.5 + 4);
      ctx.fillText(formatResonanceNumber(fMin, 1), pad.left - 6, pad.top + plotH);
    },
    [
      activeSelectedXDisplay,
      bundle,
      columnBounds,
      fMax,
      fMin,
      map,
      pad.left,
      pad.top,
      pixels,
      plotH,
      plotW,
      selectedFreqGHz,
      size.h,
      size.w,
      xMax,
      xMin,
    ],
  );

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    const dpr = typeof window !== "undefined" ? Math.min(2, window.devicePixelRatio || 1) : 1;
    canvas.width = Math.round(size.w * dpr);
    canvas.height = Math.round(size.h * dpr);
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);

    drawFieldMap(ctx, canvas, { background: "view", includeAnnotations: true });
  }, [drawFieldMap, size.h, size.w, themeRevision]);

  const commitPick = (xDisplay: number, freqGHz: number) => {
    const clampedX = Math.max(xMin, Math.min(xMax, xDisplay));
    const clampedF = Math.max(fMin, Math.min(fMax, freqGHz));
    const fieldT =
      map.isMagneticFieldAxis && Number.isFinite(map.displayScaleFromT) && map.displayScaleFromT > 0
        ? clampedX / map.displayScaleFromT
        : null;
    resonanceModuleStore.patchState({
      selectedFieldT: fieldT,
      selectedParamDisplay: clampedX,
      selectedFreqGHz: clampedF,
    });
    handleFieldMapPointPick(fieldT, clampedF, bundle, analysisContext);
  };

  const handleClick = (event: MouseEvent<HTMLCanvasElement>) => {
    const rect = event.currentTarget.getBoundingClientRect();
    const px = rect.width > 0 ? ((event.clientX - rect.left) / rect.width) * size.w : 0;
    const py = rect.height > 0 ? ((event.clientY - rect.top) / rect.height) * size.h : 0;
    // Ignore clicks in axis margins so markers never pin to corners
    if (px < pad.left || px > pad.left + plotW || py < pad.top || py > pad.top + plotH) {
      return;
    }
    const u = Math.max(0, Math.min(1, (px - pad.left) / plotW));
    const v = Math.max(0, Math.min(1, 1 - (py - pad.top) / plotH));
    commitPick(xMin + u * (xMax - xMin), fMin + v * (fMax - fMin));
  };

  const handleKeyDown = (event: KeyboardEvent<HTMLCanvasElement>) => {
    const stepX = (xMax - xMin) / Math.max(20, Math.min(50, map.nFields));
    const stepF = (fMax - fMin) / 40;
    const curX = activeSelectedXDisplay ?? 0.5 * (xMin + xMax);
    const curF = selectedFreqGHz ?? 0.5 * (fMin + fMax);

    switch (event.key) {
      case "ArrowLeft":
        event.preventDefault();
        commitPick(curX - stepX, curF);
        break;
      case "ArrowRight":
        event.preventDefault();
        commitPick(curX + stepX, curF);
        break;
      case "ArrowUp":
        event.preventDefault();
        commitPick(curX, curF + stepF);
        break;
      case "ArrowDown":
        event.preventDefault();
        commitPick(curX, curF - stepF);
        break;
      case "Home":
        event.preventDefault();
        commitPick(xMin, curF);
        break;
      case "End":
        event.preventDefault();
        commitPick(xMax, curF);
        break;
      case "Enter":
      case " ":
        event.preventDefault();
        commitPick(curX, curF);
        break;
      case "Escape":
        event.preventDefault();
        resonanceModuleStore.patchState({
          selectedFieldT: null,
          selectedParamDisplay: null,
          selectedFreqGHz: null,
        });
        break;
      default:
        break;
    }
  };

  const pickedXLabel = useMemo(() => {
    if (activeSelectedXDisplay == null) return "";
    if (!map.isNumericAxis && map.categoryLabels && map.categoryLabels.length > 0) {
      const idx = Math.max(
        0,
        Math.min(map.categoryLabels.length - 1, Math.round(activeSelectedXDisplay)),
      );
      return map.categoryLabels[idx] ?? String(idx);
    }
    const decimals = Math.abs(xMax - xMin) >= 20 ? 1 : 2;
    return formatResonanceNumber(activeSelectedXDisplay, decimals, map.sweepParamUnit || undefined);
  }, [activeSelectedXDisplay, map.categoryLabels, map.isNumericAxis, map.sweepParamUnit, xMax, xMin]);

  const mapTitleExpr = map.isMagneticFieldAxis
    ? "P(H₀, f)"
    : `P(${map.sweepParamName}, f)`;

  const suggestedPngStem = useMemo(
    () =>
      sanitizeExportFilenameStem(
        `fullmag-fmr-${map.isMagneticFieldAxis ? "field" : map.sweepParamName}-${effectiveMode}`,
        "fullmag-fmr-map",
      ),
    [effectiveMode, map.isMagneticFieldAxis, map.sweepParamName],
  );

  const pngExportConfig = useMemo<Plot3DExportDialogPngConfig>(
    () => ({
      annotationsLabel: "Include axes, ticks & Kittel fit overlay",
      onExportPng: async (pngOptions) => {
        if (typeof document === "undefined") {
          throw new Error("PNG export requires a browser document.");
        }
        const dims = resolvePlotPngDimensions(size.w, size.h, pngOptions.scale);
        const exportCanvas = document.createElement("canvas");
        exportCanvas.width = dims.width;
        exportCanvas.height = dims.height;
        const ctx = exportCanvas.getContext("2d");
        if (!ctx) {
          throw new Error("PNG export failed: unable to acquire a 2D canvas context.");
        }
        ctx.setTransform(pngOptions.scale, 0, 0, pngOptions.scale, 0, 0);
        drawFieldMap(ctx, canvasRef.current ?? hostRef.current, {
          background: pngOptions.background,
          includeAnnotations: pngOptions.annotations,
        });
        const blob = await canvasToPngBlob(exportCanvas);
        downloadBlob(blob, resolvePlotPngFilename(pngOptions.filename, suggestedPngStem));
      },
    }),
    [drawFieldMap, size.h, size.w, suggestedPngStem],
  );

  return (
    <section
      className="fm-analysis-plots__panel"
      aria-label="Field Frequency Map and Kittel Fit"
      style={{ display: "flex", flexDirection: "column", minInlineSize: 0 }}
    >
      <header className="fm-analysis-plots__header">
        <div style={{ display: "flex", alignItems: "center", gap: "var(--fm-space-2)", minInlineSize: 0 }}>
          <h3>
            {map.isMagneticFieldAxis ? "Field–Frequency Map" : "Sweep–Frequency Map"}{" "}
            <span style={{ fontFamily: "var(--fm-font-symbol)", fontStyle: "italic" }}>
              {mapTitleExpr}
            </span>
          </h3>
          <Badge variant={map.isSimulated ? "accent" : "warning"}>
            {map.isSimulated ? map.sourceLabel : "ANALYTIC MODEL"}
          </Badge>
        </div>

        <div style={{ display: "flex", alignItems: "center", gap: "var(--fm-space-2)", flexWrap: "wrap" }}>
          {map.isMagneticFieldAxis && map.hasValidLockIn ? (
            <SegmentedControl
              aria-label="Field map display representation"
              options={DISPLAY_OPTIONS}
              value={effectiveMode}
              onValueChange={(next) => resonanceModuleStore.patchState({ fieldMapMode: next })}
            />
          ) : (
            <Badge variant="secondary">
              {map.isMagneticFieldAxis ? "dP/dH unavailable" : "dP/dH disabled (non-field)"}
            </Badge>
          )}
          <Button
            aria-label="Export field-frequency map as PNG"
            onClick={() => setExportPngOpen(true)}
            size="sm"
            title="Export 2D map as PNG"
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
          height: "clamp(240px, 36vh, 360px)",
          minHeight: 220,
          flex: "0 0 auto",
          minInlineSize: 0,
          overflow: "hidden",
        }}
      >
        <canvas
          ref={canvasRef}
          tabIndex={0}
          role="application"
          aria-roledescription="2D sweep frequency heatmap"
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
          aria-label={`Clickable ${map.isMagneticFieldAxis ? "field" : map.sweepParamName} frequency heatmap canvas. Use arrow keys to step cursor, Enter to select, Escape to clear.`}
        />
      </div>

      <footer
        className="fm-analysis-plots__physical-context"
        style={{ fontVariantNumeric: "tabular-nums" }}
      >
        {activeSelectedXDisplay != null && selectedFreqGHz != null && (
          <span style={{ display: "inline-flex", alignItems: "center", gap: "var(--fm-space-2)" }}>
            <span>
              Picked: {pickedXLabel}, {formatResonanceNumber(selectedFreqGHz, 2, "GHz")}
            </span>
            <Button
              size="sm"
              variant="ghost"
              aria-label="Clear selected field-frequency marker"
              onClick={() =>
                resonanceModuleStore.patchState({
                  selectedFieldT: null,
                  selectedParamDisplay: null,
                  selectedFreqGHz: null,
                })
              }
            >
              Clear
            </Button>
          </span>
        )}
        {!map.isMagneticFieldAxis ? (
          <span>
            Non-magnetic sweep ({map.sweepParamName}
            {map.sweepParamUnit ? `, ${map.sweepParamUnit}` : ""}) — Kittel fit, Gilbert fit, and
            lock-in dP/dH require a magnetic field axis.
          </span>
        ) : bundle.kittelFit ? (
          <>
            <span>
              Kittel Fit: μ₀<em style={{ fontFamily: "var(--fm-font-symbol)" }}>M</em>
              <sub>eff</sub> = {formatResonanceNumber(bundle.kittelFit.Meff_T * 1e3, 1, "mT")}
            </span>
            <span>
              μ₀<em style={{ fontFamily: "var(--fm-font-symbol)" }}>H</em>
              <sub>k</sub> = {formatResonanceNumber(bundle.kittelFit.Hk_T * 1e3, 2, "mT")} (
              {bundle.kittelFit.hkFitted === false ? "fixed" : "fitted"})
            </span>
            <span>
              <em style={{ fontFamily: "var(--fm-font-symbol)" }}>γ</em>/2π ={" "}
              {formatResonanceNumber(bundle.kittelFit.gammaGHzPerT, 2, "GHz/T")} (g ={" "}
              {formatResonanceNumber(bundle.kittelFitGFactor ?? 2.0, 3)},{" "}
              {bundle.kittelFit.gammaFitted ? "fitted" : "fixed"})
            </span>
          </>
        ) : (
          <span>
            <strong>ANALYTIC MODEL</strong> Kittel curve active — run a field sweep or Folder Batch to fit M<sub>eff</sub> &amp; H<sub>k</sub>.
          </span>
        )}
      </footer>

      {exportPngOpen ? (
        <Plot3DExportDialog
          description={`${map.isMagneticFieldAxis ? "Field–Frequency Map" : "Sweep–Frequency Map"} ${mapTitleExpr}`}
          initialMode="png"
          onOpenChange={setExportPngOpen}
          open
          pngConfig={pngExportConfig}
          suggestedFilenameStem={suggestedPngStem}
          title="Export 2D Heatmap PNG"
        />
      ) : null}
    </section>
  );
}

"use client";

import { useEffect, useMemo, useRef, useState, type JSX, type MouseEvent } from "react";

import { analysisContextStore } from "@/kernel/analysis";
import { minMaxFinite, resolveScientificChartPalette } from "@/shared/charts/ScientificEChart";
import { Badge } from "@/shared/ui/Badge";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";
import {
  buildFieldMapPixels,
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
 * Clickable 2D Field-Frequency heatmap P(H_0, f) / lock-in dP/dH:
 * - Consumes `fmr_field_map` or `folder_sweep_map` from `derivedDatasetRegistry`
 * - Renders Kittel fit (M_eff, H_k, gamma/g) AND Decision 2B ANALYTIC MODEL Kittel curve
 * - Pure Canvas2D ImageData numeric LUT rendering (0 WebGL, flat theme tokens only)
 */
export function FieldFrequencyMapCard({ bundle }: FieldFrequencyMapCardProps): JSX.Element {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const hostRef = useRef<HTMLDivElement | null>(null);
  const [size, setSize] = useState<{ w: number; h: number }>({ w: 420, h: 255 });

  const fieldMapMode = useResonanceSelector((s) => s.fieldMapMode);
  const selectedFieldT = useResonanceSelector((s) => s.selectedFieldT);
  const selectedFreqGHz = useResonanceSelector((s) => s.selectedFreqGHz);

  const map = bundle.fieldMap;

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

  const hExtrema = minMaxFinite(map.fieldsT);
  const fExtrema = minMaxFinite(map.freqsGHz);
  const hMin = hExtrema?.min ?? 0;
  const hMax = Math.max(hMin + 1e-4, hExtrema?.max ?? 0.4);
  const fMin = fExtrema?.min ?? 0;
  const fMax = Math.max(fMin + 0.1, fExtrema?.max ?? 20);

  const pixels = useMemo(
    () => buildFieldMapPixels(map, fieldMapMode),
    [fieldMapMode, map],
  );

  useEffect(() => {
    const toCanvasX = (hT: number) => pad.left + ((hT - hMin) / (hMax - hMin)) * plotW;
    const toCanvasY = (fGHz: number) => pad.top + (1 - (fGHz - fMin) / (fMax - fMin)) * plotH;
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
    const warningTone = palette.warning;

    ctx.fillStyle = palette.panelBackground;
    ctx.fillRect(0, 0, size.w, size.h);

    // Draw rasterized heatmap via offscreen canvas scaled crisply into plot frame
    if (typeof document !== "undefined" && pixels.width > 0 && pixels.height > 0) {
      const offscreen = document.createElement("canvas");
      offscreen.width = pixels.width;
      offscreen.height = pixels.height;
      const octx = offscreen.getContext("2d");
      if (octx) {
        const img = octx.createImageData(pixels.width, pixels.height);
        img.data.set(pixels.rgba);
        octx.putImageData(img, 0, 0);
        ctx.imageSmoothingEnabled = true;
        ctx.drawImage(offscreen, pad.left, pad.top, plotW, plotH);
      }
    }

    ctx.strokeStyle = palette.borderControl;
    ctx.lineWidth = 1;
    ctx.strokeRect(pad.left, pad.top, plotW, plotH);

    // 1. Decision 2B ANALYTIC MODEL Kittel curve overlay
    if (bundle.analyticOverlayVisible && bundle.analyticKittelFieldsT.length >= 2) {
      ctx.save();
      ctx.beginPath();
      ctx.strokeStyle = warningTone;
      ctx.setLineDash([5, 3]);
      ctx.lineWidth = 1.8;
      for (let i = 0; i < bundle.analyticKittelFieldsT.length; i++) {
        const x = toCanvasX(bundle.analyticKittelFieldsT[i]!);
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
          const x = toCanvasX(bundle.analyticKittelFieldsT[i]!);
          const y = toCanvasY(bundle.analyticKittelPsswGHz[i]!);
          if (i === 0) ctx.moveTo(x, y);
          else ctx.lineTo(x, y);
        }
        ctx.stroke();
      }
      ctx.restore();
    }

    // 2. Fitted Kittel curve on simulated ridge peaks
    if (bundle.kittelFit && map.ridgeFieldsT.length >= 2) {
      ctx.beginPath();
      ctx.strokeStyle = accentMauve;
      ctx.lineWidth = 2.0;
      for (let i = 0; i < map.ridgeFieldsT.length; i++) {
        const x = toCanvasX(map.ridgeFieldsT[i]!);
        const y = toCanvasY(bundle.kittelFit.fittedGHz[i]!);
        if (i === 0) ctx.moveTo(x, y);
        else ctx.lineTo(x, y);
      }
      ctx.stroke();
    }

    // 3. Selected crosshair
    if (selectedFieldT != null && selectedFreqGHz != null) {
      const sx = toCanvasX(selectedFieldT);
      const sy = toCanvasY(selectedFreqGHz);
      if (sx >= pad.left && sx <= pad.left + plotW && sy >= pad.top && sy <= pad.top + plotH) {
        ctx.beginPath();
        ctx.arc(sx, sy, 4.8, 0, Math.PI * 2);
        ctx.fillStyle = warningTone;
        ctx.fill();
        ctx.strokeStyle = palette.background;
        ctx.lineWidth = 1.4;
        ctx.stroke();
      }
    }

    // Axis labels
    ctx.fillStyle = palette.textMuted;
    ctx.font = `11px ${palette.fontFamily}`;
    ctx.textAlign = "center";
    ctx.fillText(formatResonanceNumber(hMin * 1e3, 0), pad.left, size.h - 15);
    ctx.fillText(formatResonanceNumber(((hMin + hMax) * 0.5) * 1e3, 0), pad.left + plotW * 0.5, size.h - 15);
    ctx.fillText(formatResonanceNumber(hMax * 1e3, 0), pad.left + plotW, size.h - 15);
    ctx.font = `italic 11px ${palette.symbolFontFamily}`;
    ctx.fillText(`${map.sweepParamName} (${map.sweepParamUnit})`, pad.left + plotW * 0.5, size.h - 3);

    ctx.textAlign = "right";
    ctx.font = `11px ${palette.fontFamily}`;
    ctx.fillText(formatResonanceNumber(fMax, 1), pad.left - 6, pad.top + 9);
    ctx.fillText(formatResonanceNumber(0.5 * (fMin + fMax), 1), pad.left - 6, pad.top + plotH * 0.5 + 4);
    ctx.fillText(formatResonanceNumber(fMin, 1), pad.left - 6, pad.top + plotH);
  }, [bundle, fMax, fMin, hMax, hMin, map, pad.bottom, pad.left, pad.right, pad.top, pixels, plotH, plotW, selectedFieldT, selectedFreqGHz, size.h, size.w]);

  const handleClick = (event: MouseEvent<HTMLCanvasElement>) => {
    const rect = event.currentTarget.getBoundingClientRect();
    const px = event.clientX - rect.left;
    const py = event.clientY - rect.top;
    const u = Math.max(0, Math.min(1, (px - pad.left) / plotW));
    const v = Math.max(0, Math.min(1, 1 - (py - pad.top) / plotH));
    const fieldT = hMin + u * (hMax - hMin);
    const freqGHz = fMin + v * (fMax - fMin);
    resonanceModuleStore.patchState({ selectedFieldT: fieldT, selectedFreqGHz: freqGHz });
    handleFieldMapPointPick(fieldT, freqGHz, bundle, analysisContextStore);
  };

  return (
    <section
      className="fm-analysis-plots__panel"
      aria-label="Field Frequency Map and Kittel Fit"
      style={{ display: "flex", flexDirection: "column", minInlineSize: 0 }}
    >
      <header className="fm-analysis-plots__header">
        <div style={{ display: "flex", alignItems: "center", gap: "var(--fm-space-2)", minInlineSize: 0 }}>
          <h3>
            Field–Frequency Map{" "}
            <span style={{ fontFamily: "var(--fm-font-symbol)", fontStyle: "italic" }}>
              P(H₀, f)
            </span>
          </h3>
          <Badge variant={map.isSimulated ? "accent" : "warning"}>
            {map.isSimulated ? map.sourceLabel : "ANALYTIC MODEL"}
          </Badge>
        </div>

        <SegmentedControl
          aria-label="Field map display representation"
          options={DISPLAY_OPTIONS}
          value={fieldMapMode}
          onValueChange={(next) => resonanceModuleStore.patchState({ fieldMapMode: next })}
        />
      </header>

      <div
        ref={hostRef}
        style={{ position: "relative", minHeight: 240, flex: "1 1 auto", minInlineSize: 0 }}
      >
        <canvas
          ref={canvasRef}
          onClick={handleClick}
          style={{ width: "100%", height: "100%", display: "block", cursor: "crosshair" }}
          aria-label="Clickable field frequency heatmap canvas"
        />
      </div>

      <footer
        className="fm-analysis-plots__physical-context"
        style={{ fontVariantNumeric: "tabular-nums" }}
      >
        {bundle.kittelFit ? (
          <>
            <span>
              Kittel Fit: μ₀<em style={{ fontFamily: "var(--fm-font-symbol)" }}>M</em>_eff ={" "}
              {formatResonanceNumber(bundle.kittelFit.Meff_T * 1e3, 1, "mT")}
            </span>
            <span>
              μ₀<em style={{ fontFamily: "var(--fm-font-symbol)" }}>H</em>_k ={" "}
              {formatResonanceNumber(bundle.kittelFit.Hk_T * 1e3, 2, "mT")}
            </span>
            <span>
              <em style={{ fontFamily: "var(--fm-font-symbol)" }}>γ</em>/2π ={" "}
              {formatResonanceNumber(bundle.kittelFit.gammaGHzPerT, 2, "GHz/T")} (g ={" "}
              {formatResonanceNumber(bundle.kittelFitGFactor ?? 2.0, 3)})
            </span>
          </>
        ) : (
          <span>
            <strong>ANALYTIC MODEL</strong> Kittel curve active — run a field sweep or Folder Batch to fit M_eff &amp; H_k.
          </span>
        )}
      </footer>
    </section>
  );
}

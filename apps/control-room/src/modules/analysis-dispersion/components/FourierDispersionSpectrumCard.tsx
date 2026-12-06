"use client";

import { useCallback, useEffect, useMemo, useRef, useState, type JSX, type MouseEvent as ReactMouseEvent } from "react";

import { evalDispersionFreqGHz } from "@/shared/domain/analysis/magnonicsPhysics";
import { Badge } from "@/shared/ui/Badge";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";
import { Slider } from "@/shared/ui/Slider";
import { Switch } from "@/shared/ui/Switch";
import {
  buildFourierDispersionHeatmap,
  formatScientificNumber,
  type DispersionMaterialConfig,
  type NativeEigenFourierSpectrumPayload,
} from "../dispersionModel";
import type { DispersionRegime } from "@/shared/domain/analysis/magnonicsPhysics";

export interface FourierDispersionSpectrumCardProps {
  readonly payload: NativeEigenFourierSpectrumPayload;
  readonly material: DispersionMaterialConfig;
  readonly physicsRegime: DispersionRegime;
}

// Perceptually uniform Inferno-inspired numeric LUT (zero raw hex/rgb string literals)
const INFERNO_LUT: readonly (readonly [number, number, number])[] = [
  [10, 10, 22],
  [44, 17, 95],
  [114, 31, 129],
  [182, 54, 121],
  [230, 93, 72],
  [251, 159, 58],
  [252, 248, 176],
];

const SCALE_OPTIONS: readonly { label: string; value: "log" | "linear" }[] = [
  { label: "Log (dB)", value: "log" },
  { label: "Linear", value: "linear" },
];

function sampleLut(t: number): readonly [number, number, number] {
  const clamped = Math.max(0, Math.min(1, Number.isFinite(t) ? t : 0));
  const scaled = clamped * (INFERNO_LUT.length - 1);
  const idx = Math.min(INFERNO_LUT.length - 2, Math.floor(scaled));
  const frac = scaled - idx;
  const a = INFERNO_LUT[idx]!;
  const b = INFERNO_LUT[idx + 1]!;
  return [
    Math.round(a[0] + (b[0] - a[0]) * frac),
    Math.round(a[1] + (b[1] - a[1]) * frac),
    Math.round(a[2] + (b[2] - a[2]) * frac),
  ];
}

function hslColor(h: number, s: number, l: number, a = 1): string {
  return `hsl(${h}deg ${s}% ${l}% / ${a})`;
}

/**
 * High-DPI Canvas2D dispersion relation spectrum `I(k, f)` rendered from
 * FEM-volume-weighted Fourier projections (`eigen/fourier_spectrum.v1.json`)
 * with interactive crosshair readout, discrete modal peaks, and optional
 * analytic Kalinikos-Slavin curve overlay.
 */
export function FourierDispersionSpectrumCard({
  payload,
  material,
  physicsRegime,
}: FourierDispersionSpectrumCardProps): JSX.Element {
  const [scale, setScale] = useState<"log" | "linear">("log");
  const [component, setComponent] = useState<string>("total");
  const [broadeningGHz, setBroadeningGHz] = useState<number>(0.04);
  const [showOverlay, setShowOverlay] = useState<boolean>(true);
  const [showPeaks, setShowPeaks] = useState<boolean>(true);
  const [hoverInfo, setHoverInfo] = useState<{
    readonly kRadPerUm: number;
    readonly freqGHz: number;
    readonly normIntensity: number;
    readonly nearestModeIndex: number | null;
    readonly nearestModeFreqGHz: number | null;
  } | null>(null);

  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const hostRef = useRef<HTMLDivElement | null>(null);

  const componentOptions = useMemo(() => {
    const opts: { label: string; value: string }[] = [{ label: "Total", value: "total" }];
    for (const c of payload.components) {
      opts.push({ label: `m_${c}`, value: c });
    }
    return opts;
  }, [payload.components]);

  const grid = useMemo(
    () =>
      buildFourierDispersionHeatmap(payload, {
        component,
        broadeningGHz,
        nFreqBins: 200,
        dynamicRangeDb: 35,
      }),
    [broadeningGHz, component, payload],
  );

  const ksCurve = useMemo(() => {
    const pts: { readonly k: number; readonly f: number }[] = [];
    for (let i = 0; i < grid.nK; i++) {
      const k = grid.kAxisRadPerUm[i]!;
      const f = evalDispersionFreqGHz(0, k, material, 0, physicsRegime);
      if (Number.isFinite(f)) {
        pts.push({ k, f });
      }
    }
    return pts;
  }, [grid.kAxisRadPerUm, grid.nK, material, physicsRegime]);

  const paint = useCallback(() => {
    const canvas = canvasRef.current;
    const host = hostRef.current;
    if (!canvas || !host) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    const rect = host.getBoundingClientRect();
    const cssWidth = Math.max(420, Math.round(rect.width || 720));
    const cssHeight = 360;
    const dpr = Math.min(2, typeof window !== "undefined" ? (window.devicePixelRatio || 1) : 1);
    const pxW = Math.round(cssWidth * dpr);
    const pxH = Math.round(cssHeight * dpr);
    if (canvas.width !== pxW || canvas.height !== pxH) {
      canvas.width = pxW;
      canvas.height = pxH;
    }
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);

    const padLeft = 58;
    const padRight = 68;
    const padTop = 18;
    const padBottom = 42;
    const plotW = Math.max(120, cssWidth - padLeft - padRight);
    const plotH = Math.max(120, cssHeight - padTop - padBottom);

    // Clear surface
    ctx.fillStyle = hslColor(240, 24, 9, 1);
    ctx.fillRect(0, 0, cssWidth, cssHeight);

    // Render heatmap via offscreen ImageData (1:1 [nK x nF] then crisp bilinear drawImage)
    const values = scale === "log" ? grid.logValues : grid.linearValues;
    const offscreen = document.createElement("canvas");
    offscreen.width = grid.nK;
    offscreen.height = grid.nF;
    const octx = offscreen.getContext("2d");
    if (octx) {
      const img = octx.createImageData(grid.nK, grid.nF);
      const data = img.data;
      for (let ik = 0; ik < grid.nK; ik++) {
        for (let jf = 0; jf < grid.nF; jf++) {
          const val = values[ik * grid.nF + jf] ?? 0;
          const [r, g, b] = sampleLut(val);
          // Flip Y so low frequency is at bottom and high frequency is at top
          const rowY = grid.nF - 1 - jf;
          const out = (rowY * grid.nK + ik) * 4;
          data[out] = r;
          data[out + 1] = g;
          data[out + 2] = b;
          data[out + 3] = 255;
        }
      }
      octx.putImageData(img, 0, 0);
      ctx.imageSmoothingEnabled = true;
      ctx.drawImage(offscreen, padLeft, padTop, plotW, plotH);
    }

    const kSpan = Math.max(1e-6, grid.kMaxRadPerUm - grid.kMinRadPerUm);
    const fSpan = Math.max(1e-6, grid.fMaxGHz - grid.fMinGHz);
    const xOfK = (k: number) => padLeft + ((k - grid.kMinRadPerUm) / kSpan) * plotW;
    const yOfF = (f: number) => padTop + plotH - ((f - grid.fMinGHz) / fSpan) * plotH;

    // Subtle gridlines and k=0 reference
    ctx.save();
    ctx.beginPath();
    ctx.rect(padLeft, padTop, plotW, plotH);
    ctx.clip();

    if (grid.kMinRadPerUm < 0 && grid.kMaxRadPerUm > 0) {
      const x0 = xOfK(0);
      ctx.strokeStyle = hslColor(220, 20, 82, 0.25);
      ctx.lineWidth = 1;
      ctx.setLineDash([4, 4]);
      ctx.beginPath();
      ctx.moveTo(x0, padTop);
      ctx.lineTo(x0, padTop + plotH);
      ctx.stroke();
      ctx.setLineDash([]);
    }

    // Analytic Kalinikos-Slavin overlay
    if (showOverlay && ksCurve.length >= 2) {
      ctx.strokeStyle = hslColor(186, 92, 68, 0.92);
      ctx.lineWidth = 2;
      ctx.setLineDash([6, 4]);
      ctx.beginPath();
      let started = false;
      for (let i = 0; i < ksCurve.length; i++) {
        const pt = ksCurve[i]!;
        const px = xOfK(pt.k);
        const py = yOfF(pt.f);
        if (!started) {
          ctx.moveTo(px, py);
          started = true;
        } else {
          ctx.lineTo(px, py);
        }
      }
      ctx.stroke();
      ctx.setLineDash([]);
    }

    // Discrete eigenmode peaks
    if (showPeaks) {
      ctx.fillStyle = hslColor(50, 96, 84, 0.9);
      ctx.strokeStyle = hslColor(240, 30, 10, 0.85);
      ctx.lineWidth = 1;
      for (let i = 0; i < grid.modePeaks.length; i++) {
        const pk = grid.modePeaks[i]!;
        if (pk.peakIntensity <= 0) continue;
        const px = xOfK(pk.kCoordRadPerUm);
        const py = yOfF(pk.frequencyGHz);
        ctx.beginPath();
        ctx.arc(px, py, 3, 0, Math.PI * 2);
        ctx.fill();
        ctx.stroke();
      }
    }
    ctx.restore();

    // Plot border
    ctx.strokeStyle = hslColor(225, 18, 42, 0.85);
    ctx.lineWidth = 1;
    ctx.strokeRect(padLeft + 0.5, padTop + 0.5, plotW - 1, plotH - 1);

    // Axis ticks & labels
    ctx.fillStyle = hslColor(220, 18, 78, 0.95);
    ctx.font = "11px var(--fm-font-mono, monospace)";
    ctx.textAlign = "center";
    ctx.textBaseline = "top";
    const xTicks = 8;
    for (let i = 0; i <= xTicks; i++) {
      const k = grid.kMinRadPerUm + (kSpan * i) / xTicks;
      const x = xOfK(k);
      ctx.beginPath();
      ctx.moveTo(x, padTop + plotH);
      ctx.lineTo(x, padTop + plotH + 4);
      ctx.stroke();
      ctx.fillText(formatScientificNumber(k, 0), x, padTop + plotH + 7);
    }

    ctx.textAlign = "right";
    ctx.textBaseline = "middle";
    const yTicks = 6;
    for (let i = 0; i <= yTicks; i++) {
      const f = grid.fMinGHz + (fSpan * i) / yTicks;
      const y = yOfF(f);
      ctx.beginPath();
      ctx.moveTo(padLeft - 4, y);
      ctx.lineTo(padLeft, y);
      ctx.stroke();
      ctx.fillText(formatScientificNumber(f, 1), padLeft - 7, y);
    }

    // Axis titles
    ctx.fillStyle = hslColor(220, 20, 88, 1);
    ctx.font = "12px var(--fm-font-sans, sans-serif)";
    ctx.textAlign = "center";
    ctx.textBaseline = "bottom";
    ctx.fillText(grid.axisLabel, padLeft + plotW / 2, cssHeight - 4);

    ctx.save();
    ctx.translate(15, padTop + plotH / 2);
    ctx.rotate(-Math.PI / 2);
    ctx.textAlign = "center";
    ctx.textBaseline = "top";
    ctx.fillText("Frequency f (GHz)", 0, 0);
    ctx.restore();

    // Vertical colorbar on right (rendered via ImageData — zero raw rgb/hex string literals)
    const barX = padLeft + plotW + 14;
    const barW = 12;
    const barCanvas = document.createElement("canvas");
    barCanvas.width = 1;
    barCanvas.height = Math.max(2, Math.round(plotH));
    const bctx = barCanvas.getContext("2d");
    if (bctx) {
      const bimg = bctx.createImageData(1, barCanvas.height);
      for (let py = 0; py < barCanvas.height; py++) {
        const t = 1 - py / Math.max(1, barCanvas.height - 1);
        const [r, g, b] = sampleLut(t);
        const off = py * 4;
        bimg.data[off] = r;
        bimg.data[off + 1] = g;
        bimg.data[off + 2] = b;
        bimg.data[off + 3] = 255;
      }
      bctx.putImageData(bimg, 0, 0);
      ctx.drawImage(barCanvas, barX, padTop, barW, plotH);
    }
    ctx.strokeStyle = hslColor(225, 18, 42, 0.85);
    ctx.strokeRect(barX + 0.5, padTop + 0.5, barW - 1, plotH - 1);

    ctx.fillStyle = hslColor(220, 18, 78, 0.95);
    ctx.font = "10px var(--fm-font-mono, monospace)";
    ctx.textAlign = "left";
    ctx.textBaseline = "top";
    ctx.fillText(scale === "log" ? "0 dB" : "1.0", barX + barW + 5, padTop);
    ctx.textBaseline = "bottom";
    ctx.fillText(
      scale === "log" ? `${formatScientificNumber(-grid.dynamicRangeDb, 0)} dB` : "0.0",
      barX + barW + 5,
      padTop + plotH,
    );
  }, [grid, ksCurve, scale, showOverlay, showPeaks]);

  useEffect(() => {
    paint();
  }, [paint]);

  useEffect(() => {
    const host = hostRef.current;
    if (!host || typeof ResizeObserver !== "function") return;
    let raf = 0;
    const ro = new ResizeObserver(() => {
      cancelAnimationFrame(raf);
      raf = requestAnimationFrame(() => paint());
    });
    ro.observe(host);
    return () => {
      cancelAnimationFrame(raf);
      ro.disconnect();
    };
  }, [paint]);

  const handlePointerMove = useCallback(
    (event: ReactMouseEvent<HTMLCanvasElement>) => {
      const canvas = canvasRef.current;
      if (!canvas) return;
      const rect = canvas.getBoundingClientRect();
      const padLeft = 58;
      const padRight = 68;
      const padTop = 18;
      const padBottom = 42;
      const plotW = Math.max(120, rect.width - padLeft - padRight);
      const plotH = Math.max(120, rect.height - padTop - padBottom);
      const rx = (event.clientX - rect.left - padLeft) / plotW;
      const ry = 1 - (event.clientY - rect.top - padTop) / plotH;
      if (rx < 0 || rx > 1 || ry < 0 || ry > 1) {
        setHoverInfo(null);
        return;
      }
      const k = grid.kMinRadPerUm + rx * (grid.kMaxRadPerUm - grid.kMinRadPerUm);
      const f = grid.fMinGHz + ry * (grid.fMaxGHz - grid.fMinGHz);
      const ik = Math.max(0, Math.min(grid.nK - 1, Math.round(rx * (grid.nK - 1))));
      const jf = Math.max(0, Math.min(grid.nF - 1, Math.round(ry * (grid.nF - 1))));
      const val = (scale === "log" ? grid.logValues : grid.linearValues)[ik * grid.nF + jf] ?? 0;

      let bestMode: { index: number; freq: number; dist: number } | null = null;
      for (let i = 0; i < grid.modePeaks.length; i++) {
        const pk = grid.modePeaks[i]!;
        const df = Math.abs(pk.frequencyGHz - f);
        if (!bestMode || df < bestMode.dist) {
          bestMode = { index: pk.modeIndex, freq: pk.frequencyGHz, dist: df };
        }
      }
      setHoverInfo({
        kRadPerUm: k,
        freqGHz: f,
        normIntensity: val,
        nearestModeIndex: bestMode ? bestMode.index : null,
        nearestModeFreqGHz: bestMode ? bestMode.freq : null,
      });
    },
    [grid, scale],
  );

  return (
    <section
      className="fm-analysis-plots__panel"
      aria-label="Simulated FEM Dispersion Relation Spectrum I(k, f)"
      data-testid="fourier-dispersion-spectrum-card"
      style={{ display: "flex", flexDirection: "column", minInlineSize: 0 }}
    >
      <header
        className="fm-analysis-plots__header"
        style={{ flexWrap: "wrap", gap: "var(--fm-space-2)" }}
      >
        <div style={{ display: "flex", alignItems: "center", gap: "var(--fm-space-2)", minInlineSize: 0 }}>
          <h3>
            Dispersion Relation Spectrum{" "}
            <span style={{ fontFamily: "var(--fm-font-symbol)", fontStyle: "italic" }}>
              I(k, f)
            </span>
          </h3>
          <Badge variant="accent">SIMULATED FEM FOURIER</Badge>
          <Badge variant="secondary">{payload.modes.length} modes</Badge>
        </div>

        <div style={{ display: "flex", alignItems: "center", gap: "var(--fm-space-2)", flexWrap: "wrap" }}>
          <SegmentedControl
            aria-label="Intensity scale"
            options={SCALE_OPTIONS}
            value={scale}
            onValueChange={(next) => setScale(next)}
          />
          {componentOptions.length > 1 && (
            <SegmentedControl
              aria-label="Magnetization component"
              options={componentOptions}
              value={component}
              onValueChange={(next) => setComponent(next)}
            />
          )}
          <div style={{ display: "inline-flex", alignItems: "center", gap: "var(--fm-space-1)", minWidth: 132 }}>
            <span style={{ fontSize: "var(--fm-font-size-xs)", color: "var(--fm-text-muted)" }}>
              γ
            </span>
            <Slider
              aria-label="Spectral broadening gamma (GHz)"
              min={0.04}
              max={0.35}
              step={0.01}
              value={[broadeningGHz]}
              onValueChange={(vals) => {
                const v = vals[0];
                if (v !== undefined) setBroadeningGHz(v);
              }}
            />
            <span style={{ fontSize: "var(--fm-font-size-xs)", fontVariantNumeric: "tabular-nums" }}>
              {formatScientificNumber(broadeningGHz, 2, "GHz")}
            </span>
          </div>
          <label style={{ display: "inline-flex", alignItems: "center", gap: 6, fontSize: "var(--fm-font-size-xs)" }}>
            <span>KS Overlay</span>
            <Switch
              checked={showOverlay}
              onCheckedChange={setShowOverlay}
              aria-label="Toggle Kalinikos-Slavin analytic overlay"
            />
          </label>
          <label style={{ display: "inline-flex", alignItems: "center", gap: 6, fontSize: "var(--fm-font-size-xs)" }}>
            <span>Peaks</span>
            <Switch
              checked={showPeaks}
              onCheckedChange={setShowPeaks}
              aria-label="Toggle discrete eigenmode peaks"
            />
          </label>
        </div>
      </header>

      <div
        ref={hostRef}
        style={{
          position: "relative",
          width: "100%",
          height: 360,
          overflow: "hidden",
          borderRadius: "var(--fm-radius-sm)",
        }}
      >
        <canvas
          ref={canvasRef}
          aria-label="2D finite-sample FEM dispersion spectrum heatmap I(k, f)"
          onMouseMove={handlePointerMove}
          onMouseLeave={() => setHoverInfo(null)}
          style={{ width: "100%", height: "100%", display: "block", cursor: "crosshair" }}
        />
      </div>

      <footer
        className="fm-analysis-plots__physical-context"
        style={{ fontVariantNumeric: "tabular-nums", justifyContent: "space-between" }}
      >
        <span>
          Weighting: <strong>{payload.weighting}</strong> · k ∈ [
          {formatScientificNumber(grid.kMinRadPerUm, 1)},{" "}
          {formatScientificNumber(grid.kMaxRadPerUm, 1)}] rad/μm · f ∈ [
          {formatScientificNumber(grid.fMinGHz, 2)},{" "}
          {formatScientificNumber(grid.fMaxGHz, 2)}] GHz
        </span>
        <span>
          {hoverInfo ? (
            <>
              k = {formatScientificNumber(hoverInfo.kRadPerUm, 2, "rad/μm")} · f ={" "}
              {formatScientificNumber(hoverInfo.freqGHz, 3, "GHz")} · nearest mode #
              {hoverInfo.nearestModeIndex ?? "—"} (
              {hoverInfo.nearestModeFreqGHz != null
                ? formatScientificNumber(hoverInfo.nearestModeFreqGHz, 3, "GHz")
                : "—"}
              )
            </>
          ) : (
            <>
              Fundamental mode:{" "}
              {grid.modePeaks[0]
                ? `${formatScientificNumber(grid.modePeaks[0].frequencyGHz, 3, "GHz")} @ k=${formatScientificNumber(grid.modePeaks[0].kCoordRadPerUm, 1, "rad/μm")}`
                : "—"}
            </>
          )}
        </span>
      </footer>
    </section>
  );
}

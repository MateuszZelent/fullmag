"use client";

import {
  Box,
  Camera,
  Columns2,
  Download,
  ExternalLink,
  Layers,
  RotateCcw,
  X,
} from "lucide-react";
import {
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  type JSX,
  type PointerEvent as ReactPointerEvent,
} from "react";

import {
  useAnalysisContextSelector,
  useAnalysisContextStore,
  useAnalysisRunCatalogSelector,
} from "@/kernel/analysis";
import {
  classifyWavevectorAxis,
} from "@/shared/domain/analysis/eigenWavevector";
import {
  evalDispersionFreqGHz,
  type DispersionRegime,
} from "@/shared/domain/analysis/magnonicsPhysics";
import { KernelContext } from "@/kernel/KernelContext";
import { useFourierModeQuery } from "@/kernel/resources/useFourierModeQuery";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";
import { Slider } from "@/shared/ui/Slider";
import { Switch } from "@/shared/ui/Switch";

import {
  buildFourierDispersionHeatmap,
  formatScientificNumber,
  pickNearestFourierMode,
  projectLabXYToDispersionReference,
  rankFourierModesAtK,
  resolveWaveguideConfinement,
  type DispersionMaterialConfig,
  type NativeEigenFourierSpectrumPayload,
} from "../dispersionModel";
import {
  dispersionModuleStore,
  useDispersionSelector,
  type SelectedFourierMode,
} from "../dispersionStore";
import {
  getSavedModeAvailabilityForActiveRun,
  resolveFourierModeFieldAvailability,
  jumpToFourierModeVisualization,
  sampleFourierLut,
  syncFourierModeFieldSelection,
} from "../fourierColormap";

export interface FourierDispersionSpectrumCardProps {
  readonly payload: NativeEigenFourierSpectrumPayload;
  readonly material: DispersionMaterialConfig;
  readonly physicsRegime: DispersionRegime;
  readonly spectrumSampleCount?: number | null;
}

const SCALE_OPTIONS: readonly { label: string; value: "log" | "linear" }[] = [
  { label: "Log (dB)", value: "log" },
  { label: "Linear", value: "linear" },
];

const KERNEL_OPTIONS: readonly { label: string; value: "gaussian" | "lorentzian" }[] = [
  { label: "Gauss", value: "gaussian" },
  { label: "Lorentz", value: "lorentzian" },
];

function downloadFourierExport(blob: Blob, filename: string): void {
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = url;
  a.download = filename;
  a.click();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}

function findFourierPlotColumn(edges: readonly number[], k: number): number {
  let lo = 0;
  let hi = Math.max(0, edges.length - 2);
  while (lo < hi) {
    const mid = Math.floor((lo + hi) / 2);
    if (k < edges[mid + 1]!) hi = mid;
    else lo = mid + 1;
  }
  return lo;
}

function hslColor(h: number, s: number, l: number, a = 1): string {
  return `hsl(${h}deg ${s}% ${l}% / ${a})`;
}

interface PlotLayout {
  readonly cssWidth: number;
  readonly cssHeight: number;
  readonly padLeft: number;
  readonly padRight: number;
  readonly padTop: number;
  readonly padBottom: number;
  readonly plotW: number;
  readonly plotH: number;
}

function computePlotLayout(rectWidth: number, showColorbar: boolean): PlotLayout {
  const cssWidth = Math.max(220, Math.round(rectWidth || 640));
  const cssHeight = 360;
  const padLeft = cssWidth < 380 ? 46 : 58;
  const padRight = showColorbar ? (cssWidth < 380 ? 58 : 72) : 16;
  const padTop = 18;
  const padBottom = 42;
  const plotW = Math.max(96, cssWidth - padLeft - padRight);
  const plotH = Math.max(120, cssHeight - padTop - padBottom);
  return { cssWidth, cssHeight, padLeft, padRight, padTop, padBottom, plotW, plotH };
}

/**
 * Interactive High-DPI Canvas2D dispersion relation spectrum `I(k, f)` rendered
 * from FEM-volume-weighted Fourier projections (`eigen/fourier_spectrum.v1.json`).
 *
 * Supports:
 * - Full Plot & Colorbar management synced with the right inspector (colormap,
 *   Log dB / Linear scale, manual colorbar range, manual k/f axis bounds, grid)
 * - Drag-to-zoom rectangle + double-click auto-range reset
 * - Click any mode dot/region to select that eigenmode and jump directly to
 *   its 2D/3D spatial visualization, Eigensolve tab, or A/B mode comparison
 * - Direct PNG & CSV spectrum export
 */
export function FourierDispersionSpectrumCard({
  payload,
  material,
  physicsRegime,
  spectrumSampleCount = null,
}: FourierDispersionSpectrumCardProps): JSX.Element {
  const analysisContext = useAnalysisContextStore();
  const api = useContext(KernelContext)?.api;
  const activeSource = useAnalysisContextSelector((s) => s.activeSource);
  useAnalysisRunCatalogSelector((s) => s.revision);
  const kProjectionCount = payload.kVectorsRadPerM.length;

  const scale = useDispersionSelector((s) => s.fourierScale);
  const kernel = useDispersionSelector((s) => s.fourierKernel);
  const component = useDispersionSelector((s) => s.fourierComponent);
  const broadeningGHz = useDispersionSelector((s) => s.fourierBroadeningGHz);
  const freqBins = useDispersionSelector((s) => s.fourierFreqBins);
  const colormap = useDispersionSelector((s) => s.fourierColormap);
  const dbMin = useDispersionSelector((s) => s.fourierDbMin);
  const dbMax = useDispersionSelector((s) => s.fourierDbMax);
  const linearMin = useDispersionSelector((s) => s.fourierLinearMin);
  const linearMax = useDispersionSelector((s) => s.fourierLinearMax);
  const showHeatmap = useDispersionSelector((s) => s.fourierShowHeatmap);
  const colorbarEnabled = useDispersionSelector((s) => s.fourierShowColorbar);
  const showColorbar = showHeatmap && colorbarEnabled;
  const customKMin = useDispersionSelector((s) => s.fourierKMinRadPerUm);
  const customKMax = useDispersionSelector((s) => s.fourierKMaxRadPerUm);
  const customFMin = useDispersionSelector((s) => s.fourierFMinGHz);
  const customFMax = useDispersionSelector((s) => s.fourierFMaxGHz);
  const showOverlay = useAnalysisContextSelector((s) => s.analyticOverlayEnabled);
  const showPssw = useDispersionSelector((s) => s.showPssw);
  const showPeaks = useDispersionSelector((s) => s.fourierShowPeaks);
  const showGrid = useDispersionSelector((s) => s.fourierShowGrid);
  const showK0Line = useDispersionSelector((s) => s.fourierShowK0Line);
  const selectedMode = useDispersionSelector((s) => s.selectedFourierMode);

  const [inspectedK, setInspectedK] = useState<{ payload: typeof payload; index: number } | null>(null);
  const [hoverInfo, setHoverInfo] = useState<{
    readonly kRadPerUm: number;
    readonly freqGHz: number;
    readonly normIntensity: number;
    readonly nearestMode: SelectedFourierMode | null;
  } | null>(null);
  const [dragBox, setDragBox] = useState<{
    readonly startX: number;
    readonly startY: number;
    readonly curX: number;
    readonly curY: number;
  } | null>(null);

  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const hostRef = useRef<HTMLDivElement | null>(null);
  const isSinglePointK = payload.kVectorsRadPerM.length === 1;

  const componentOptions = useMemo(() => {
    const opts: { label: string; value: string }[] = [{ label: "Total", value: "total" }];
    for (const c of payload.components) {
      opts.push({ label: `m_${c}`, value: c });
    }
    return opts;
  }, [payload.components]);

  const effectiveComponent = useMemo(() => {
    if (component === "total" || payload.components.includes(component)) return component;
    return "total";
  }, [component, payload.components]);

  const grid = useMemo(
    () =>
      buildFourierDispersionHeatmap(payload, {
        component: effectiveComponent,
        broadeningGHz,
        kernel,
        nFreqBins: freqBins,
      }),
    [broadeningGHz, effectiveComponent, freqBins, kernel, payload],
  );

  // Active axis ranges (manual override or auto grid bounds)
  const viewKMin =
    customKMin !== null && Number.isFinite(customKMin) ? customKMin : (grid.kCellEdgesRadPerUm[0] ?? grid.kMinRadPerUm);
  const viewKMax =
    customKMax !== null && Number.isFinite(customKMax) && customKMax > viewKMin
      ? customKMax
      : Math.max(viewKMin + 1e-6, grid.kCellEdgesRadPerUm[grid.nK] ?? grid.kMaxRadPerUm);
  const viewFMin =
    customFMin !== null && Number.isFinite(customFMin) ? customFMin : grid.fMinGHz;
  const viewFMax =
    customFMax !== null && Number.isFinite(customFMax) && customFMax > viewFMin
      ? customFMax
      : Math.max(viewFMin + 0.05, grid.fMaxGHz);

  const isZoomed =
    customKMin !== null ||
    customKMax !== null ||
    customFMin !== null ||
    customFMax !== null;

  const modelAzimuth = material.referenceAzimuthDeg;
  const direction = grid.kAxisDirection;
  const origin = grid.kAxisOriginRadPerM;
  const referenceAvailable = modelAzimuth != null && direction !== null && origin !== null &&
    Math.abs(direction[2]) < 1e-8 && Math.abs(origin[2]) < 1e-3;

  const vectorAtPlotCoordinate = useCallback((k: number): readonly [number, number, number] => {
    if (direction && origin) {
      const along = origin[0] * direction[0] + origin[1] * direction[1] + origin[2] * direction[2];
      const delta = k * 1e6 - along;
      return [
        origin[0] + delta * direction[0],
        origin[1] + delta * direction[1],
        origin[2] + delta * direction[2],
      ];
    }
    const index = findFourierPlotColumn(grid.kCellEdgesRadPerUm, k);
    return grid.kVectorsRadPerM[index] ?? payload.kVectorsRadPerM[0]!;
  }, [direction, grid.kCellEdgesRadPerUm, grid.kVectorsRadPerM, origin, payload.kVectorsRadPerM]);

  const plotCoordinateOfVector = useCallback((v: readonly [number, number, number]): number => {
    if (direction) {
      return (v[0] * direction[0] + v[1] * direction[1] + v[2] * direction[2]) * 1e-6;
    }
    let nearestIndex = 0;
    let minDistance = Infinity;
    grid.kVectorsRadPerM.forEach((point, index) => {
      const distance = Math.hypot(v[0] - point[0], v[1] - point[1], v[2] - point[2]);
      if (distance < minDistance) {
        nearestIndex = index;
        minDistance = distance;
      }
    });
    return grid.kAxisRadPerUm[nearestIndex] ?? 0;
  }, [direction, grid.kAxisRadPerUm, grid.kVectorsRadPerM]);

  const { referenceCurve, secondaryReferenceCurves } = useMemo(() => {
    if (!showOverlay || !referenceAvailable || modelAzimuth == null || !direction) {
      return {
        referenceCurve: [] as { readonly k: number; readonly f: number }[],
        secondaryReferenceCurves: [] as {
          readonly color: string;
          readonly points: readonly { readonly k: number; readonly f: number }[];
        }[],
      };
    }
    const [dirPar, dirPerp] = projectLabXYToDispersionReference(
      direction[0],
      direction[1],
      modelAzimuth,
    );
    const dirNorm = Math.hypot(dirPar, dirPerp) || 1;
    const uPar = dirPar / dirNorm;
    const uPerp = dirPerp / dirNorm;
    const waveguide = resolveWaveguideConfinement(
      material,
      Math.abs(uPar) >= 0.98 ? "bv" : "de",
    );
    const activeMat = waveguide.effectiveMaterial;
    const kPerp0 = waveguide.kPerpFundamentalRadPerUm;

    const primaryPts: { readonly k: number; readonly f: number }[] = [];
    const transversePts: { readonly k: number; readonly f: number }[] = [];
    const psswPts: { readonly k: number; readonly f: number }[] = [];
    const nPts = Math.max(120, Math.min(500, grid.nK));
    const secondarySubband = activeMat.subbandIndex > 0 ? 0 : 1;

    for (let i = 0; i < nPts; i++) {
      const k = viewKMin + ((viewKMax - viewKMin) * i) / (nPts - 1);
      const [x, y] = vectorAtPlotCoordinate(k);
      const [kParallel, kPerpendicular] = projectLabXYToDispersionReference(
        x * 1e-6,
        y * 1e-6,
        modelAzimuth,
      );
      const effKPar = kParallel - kPerp0 * uPerp;
      const effKPerp = kPerpendicular + kPerp0 * uPar;
      const f = evalDispersionFreqGHz(
        effKPar,
        effKPerp,
        activeMat,
        activeMat.subbandIndex,
        physicsRegime,
      );
      if (Number.isFinite(f)) primaryPts.push({ k, f });

      if (waveguide.active && kPerp0 > 0) {
        // First even higher transverse waveguide mode (n_y = 2 -> 3 * pi / w_eff)
        const kPerp2 = 3 * kPerp0;
        const fTrans = evalDispersionFreqGHz(
          kParallel - kPerp2 * uPerp,
          kPerpendicular + kPerp2 * uPar,
          activeMat,
          activeMat.subbandIndex,
          physicsRegime,
        );
        if (Number.isFinite(fTrans)) transversePts.push({ k, f: fTrans });
      }

      if (showPssw) {
        const fPssw = evalDispersionFreqGHz(
          effKPar,
          effKPerp,
          activeMat,
          secondarySubband,
          physicsRegime,
        );
        if (Number.isFinite(fPssw)) psswPts.push({ k, f: fPssw });
      }
    }

    const extras: {
      readonly color: string;
      readonly points: readonly { readonly k: number; readonly f: number }[];
    }[] = [];
    if (transversePts.length >= 2) {
      extras.push({ color: hslColor(198, 86, 70, 0.56), points: transversePts });
    }
    if (psswPts.length >= 2) {
      extras.push({ color: hslColor(272, 84, 76, 0.72), points: psswPts });
    }
    return { referenceCurve: primaryPts, secondaryReferenceCurves: extras };
  }, [
    direction,
    grid.nK,
    material,
    modelAzimuth,
    physicsRegime,
    referenceAvailable,
    showOverlay,
    showPssw,
    vectorAtPlotCoordinate,
    viewKMax,
    viewKMin,
  ]);

  const heatmapOffscreen = useMemo(() => {
    if (!showHeatmap || typeof document === "undefined") return null;
    const offscreen = document.createElement("canvas");
    offscreen.width = grid.nK;
    offscreen.height = grid.nF;
    const octx = offscreen.getContext("2d");
    if (!octx) return null;

    const img = octx.createImageData(grid.nK, grid.nF);
    const data = img.data;
    const loDb = Math.min(dbMin, dbMax - 1);
    const hiDb = Math.max(dbMax, loDb + 1);
    const invDbSpan = 1 / Math.max(1e-6, hiDb - loDb);
    const loLin = Math.max(0, Math.min(linearMin, linearMax - 0.001));
    const hiLin = Math.max(loLin + 0.001, linearMax);
    const invLinSpan = 1 / Math.max(1e-6, hiLin - loLin);

    for (let ik = 0; ik < grid.nK; ik++) {
      const colOffset = ik * grid.nF;
      for (let jf = 0; jf < grid.nF; jf++) {
        const norm = grid.linearValues[colOffset + jf] ?? 0;
        let t: number;
        if (scale === "log") {
          const db = norm <= 1e-12 ? loDb : 10 * Math.log10(norm);
          t = Math.max(0, Math.min(1, (db - loDb) * invDbSpan));
        } else {
          t = Math.max(0, Math.min(1, (norm - loLin) * invLinSpan));
        }
        const [r, g, b] = sampleFourierLut(colormap, t);
        const rowY = grid.nF - 1 - jf;
        const out = (rowY * grid.nK + ik) * 4;
        data[out] = r;
        data[out + 1] = g;
        data[out + 2] = b;
        data[out + 3] = 255;
      }
    }
    octx.putImageData(img, 0, 0);
    return offscreen;
  }, [colormap, dbMax, dbMin, grid, linearMax, linearMin, scale, showHeatmap]);

  const paint = useCallback(() => {
    const canvas = canvasRef.current;
    const host = hostRef.current;
    if (!canvas || !host) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    const rect = host.getBoundingClientRect();
    const layout = computePlotLayout(rect.width, showColorbar);
    const { cssWidth, cssHeight, padLeft, padTop, plotW, plotH } = layout;
    const dpr = Math.min(2, typeof window !== "undefined" ? (window.devicePixelRatio || 1) : 1);
    const pxW = Math.round(cssWidth * dpr);
    const pxH = Math.round(cssHeight * dpr);
    if (canvas.width !== pxW || canvas.height !== pxH) {
      canvas.width = pxW;
      canvas.height = pxH;
    }
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);

    // Background
    ctx.fillStyle = hslColor(240, 24, 9, 1);
    ctx.fillRect(0, 0, cssWidth, cssHeight);

    const kSpan = Math.max(1e-6, viewKMax - viewKMin);
    const fSpan = Math.max(1e-6, viewFMax - viewFMin);
    const xOfK = (k: number) => padLeft + ((k - viewKMin) / kSpan) * plotW;
    const yOfF = (f: number) => padTop + plotH - ((f - viewFMin) / fSpan) * plotH;

    // Clipped plot interior
    ctx.save();
    ctx.beginPath();
    ctx.rect(padLeft, padTop, plotW, plotH);
    ctx.clip();

    // Each observed k has its own cell on an irregular grid.
    if (heatmapOffscreen) {
      const destY0 = yOfF(grid.fMaxGHz);
      const destY1 = yOfF(grid.fMinGHz);
      ctx.imageSmoothingEnabled = false;
      for (let i = 0; i < grid.nK; i++) {
        const left = grid.kCellEdgesRadPerUm[i]!;
        const right = grid.kCellEdgesRadPerUm[i + 1]!;
        if (right < viewKMin || left > viewKMax) continue;
        const x0 = xOfK(left);
        const x1 = xOfK(right);
        ctx.drawImage(heatmapOffscreen, i, 0, 1, grid.nF, x0, destY0, x1 - x0, destY1 - destY0);
      }
    }

    // Subtle interior gridlines
    const xTicks = cssWidth < 380 ? 4 : 8;
    const yTicks = 6;
    if (showGrid) {
      ctx.strokeStyle = hslColor(220, 20, 82, 0.12);
      ctx.lineWidth = 1;
      for (let i = 1; i < xTicks; i++) {
        const x = Math.round(padLeft + (plotW * i) / xTicks) + 0.5;
        ctx.beginPath();
        ctx.moveTo(x, padTop);
        ctx.lineTo(x, padTop + plotH);
        ctx.stroke();
      }
      for (let i = 1; i < yTicks; i++) {
        const y = Math.round(padTop + (plotH * i) / yTicks) + 0.5;
        ctx.beginPath();
        ctx.moveTo(padLeft, y);
        ctx.lineTo(padLeft + plotW, y);
        ctx.stroke();
      }
    }

    if (showK0Line && grid.kCoordinatesKind === "signed_projection" && viewKMin < 0 && viewKMax > 0) {
      const x0 = xOfK(0);
      ctx.strokeStyle = hslColor(220, 20, 84, 0.34);
      ctx.lineWidth = 1;
      ctx.setLineDash([4, 4]);
      ctx.beginPath();
      ctx.moveTo(x0, padTop);
      ctx.lineTo(x0, padTop + plotH);
      ctx.stroke();
      ctx.setLineDash([]);
    }

    // Secondary waveguide / PSSW analytical branches (if active)
    for (const extra of secondaryReferenceCurves) {
      ctx.strokeStyle = extra.color;
      ctx.lineWidth = 1.4;
      ctx.setLineDash([4, 4]);
      ctx.beginPath();
      let started = false;
      for (let i = 0; i < extra.points.length; i++) {
        const pt = extra.points[i]!;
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

    // Uniform reference in the same laboratory frame as the Fourier samples.
    if (referenceCurve.length >= 2) {
      ctx.strokeStyle = hslColor(186, 92, 68, 0.92);
      ctx.lineWidth = 2;
      ctx.setLineDash([6, 4]);
      ctx.beginPath();
      let started = false;
      for (let i = 0; i < referenceCurve.length; i++) {
        const pt = referenceCurve[i]!;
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
      for (let i = 0; i < grid.modePeaks.length; i++) {
        const pk = grid.modePeaks[i]!;
        if (pk.peakIntensity <= 0) continue;
        const px = xOfK(pk.kCoordRadPerUm);
        const py = yOfF(pk.frequencyGHz);
        if (px < padLeft - 8 || px > padLeft + plotW + 8 || py < padTop - 8 || py > padTop + plotH + 8) {
          continue;
        }
        const isHovered = hoverInfo?.nearestMode?.modeIndex === pk.modeIndex;
        const isSelected = selectedMode?.modeIndex === pk.modeIndex;
        ctx.fillStyle = isSelected
          ? hslColor(186, 98, 72, 1)
          : isHovered
            ? hslColor(52, 100, 92, 1)
            : hslColor(50, 96, 84, 0.88);
        ctx.strokeStyle = hslColor(240, 30, 10, 0.9);
        ctx.lineWidth = isSelected ? 1.6 : 1;
        ctx.beginPath();
        ctx.arc(px, py, isSelected ? 4.8 : isHovered ? 4 : 2.8, 0, Math.PI * 2);
        ctx.fill();
        ctx.stroke();
      }
    }

    // Selected mode crosshair & reticle (+ symmetric twin reticle for standing k=0 modes)
    if (selectedMode) {
      const sx = xOfK(selectedMode.kCoordRadPerUm);
      const sy = yOfF(selectedMode.frequencyGHz);
      ctx.strokeStyle = hslColor(186, 96, 72, 0.55);
      ctx.lineWidth = 1;
      ctx.setLineDash([3, 3]);
      ctx.beginPath();
      ctx.moveTo(sx, padTop);
      ctx.lineTo(sx, padTop + plotH);
      ctx.moveTo(padLeft, sy);
      ctx.lineTo(padLeft + plotW, sy);
      ctx.stroke();
      ctx.setLineDash([]);

      if (
        selectedMode.isSymmetricStandingWave &&
        selectedMode.mirrorKCoordRadPerUm != null &&
        Number.isFinite(selectedMode.mirrorKCoordRadPerUm)
      ) {
        const mx = xOfK(selectedMode.mirrorKCoordRadPerUm);
        ctx.strokeStyle = hslColor(186, 86, 70, 0.58);
        ctx.lineWidth = 1.5;
        ctx.setLineDash([3, 2]);
        ctx.beginPath();
        ctx.arc(mx, sy, 7.5, 0, Math.PI * 2);
        ctx.stroke();
        ctx.setLineDash([]);
      }

      ctx.strokeStyle = hslColor(186, 98, 74, 0.95);
      ctx.lineWidth = 2;
      ctx.beginPath();
      ctx.arc(sx, sy, 8.5, 0, Math.PI * 2);
      ctx.stroke();

      const tag = selectedMode.isSymmetricStandingWave
        ? `M${selectedMode.modeIndex + 1} · ${selectedMode.frequencyGHz.toFixed(2)} GHz · ±${Math.abs(selectedMode.kCoordRadPerUm).toFixed(1)}`
        : `M${selectedMode.modeIndex + 1} · ${selectedMode.frequencyGHz.toFixed(2)} GHz`;
      ctx.font = "11px var(--fm-font-mono, monospace)";
      const tw = ctx.measureText(tag).width + 10;
      const boxX = Math.min(padLeft + plotW - tw - 4, Math.max(padLeft + 4, sx + 12));
      const boxY = Math.max(padTop + 4, sy - 24);
      ctx.fillStyle = hslColor(240, 26, 12, 0.92);
      ctx.strokeStyle = hslColor(186, 92, 68, 0.85);
      ctx.lineWidth = 1;
      ctx.fillRect(boxX, boxY, tw, 18);
      ctx.strokeRect(boxX + 0.5, boxY + 0.5, tw - 1, 17);
      ctx.fillStyle = hslColor(186, 96, 86, 1);
      ctx.textAlign = "left";
      ctx.textBaseline = "middle";
      ctx.fillText(tag, boxX + 5, boxY + 9);
    }

    // Interactive drag-to-zoom selection rectangle
    if (dragBox) {
      const rx = Math.min(dragBox.startX, dragBox.curX);
      const ry = Math.min(dragBox.startY, dragBox.curY);
      const rw = Math.abs(dragBox.curX - dragBox.startX);
      const rh = Math.abs(dragBox.curY - dragBox.startY);
      if (rw > 4 && rh > 4) {
        ctx.fillStyle = hslColor(272, 76, 68, 0.18);
        ctx.strokeStyle = hslColor(272, 86, 76, 0.92);
        ctx.lineWidth = 1.5;
        ctx.setLineDash([4, 3]);
        ctx.fillRect(rx, ry, rw, rh);
        ctx.strokeRect(rx + 0.5, ry + 0.5, rw - 1, rh - 1);
        ctx.setLineDash([]);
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
    for (let i = 0; i <= xTicks; i++) {
      const k = viewKMin + (kSpan * i) / xTicks;
      const x = xOfK(k);
      ctx.beginPath();
      ctx.moveTo(x, padTop + plotH);
      ctx.lineTo(x, padTop + plotH + 4);
      ctx.stroke();
      ctx.fillText(formatScientificNumber(k, kSpan < 10 ? 1 : 0), x, padTop + plotH + 7);
    }

    ctx.textAlign = "right";
    ctx.textBaseline = "middle";
    for (let i = 0; i <= yTicks; i++) {
      const f = viewFMin + (fSpan * i) / yTicks;
      const y = yOfF(f);
      ctx.beginPath();
      ctx.moveTo(padLeft - 4, y);
      ctx.lineTo(padLeft, y);
      ctx.stroke();
      ctx.fillText(formatScientificNumber(f, fSpan < 0.8 ? 2 : 1), padLeft - 7, y);
    }

    // Axis titles
    ctx.fillStyle = hslColor(220, 20, 88, 1);
    ctx.font = "12px var(--fm-font-sans, sans-serif)";
    ctx.textAlign = "center";
    ctx.textBaseline = "bottom";
    ctx.fillText(grid.axisLabel, padLeft + plotW / 2, cssHeight - 4);

    ctx.save();
    ctx.translate(14, padTop + plotH / 2);
    ctx.rotate(-Math.PI / 2);
    ctx.textAlign = "center";
    ctx.textBaseline = "top";
    ctx.fillText("Frequency f (GHz)", 0, 0);
    ctx.restore();

    // Vertical colorbar on right (rendered via ImageData)
    if (showColorbar) {
      const barX = padLeft + plotW + 12;
      const barW = 12;
      const barCanvas = document.createElement("canvas");
      barCanvas.width = 1;
      barCanvas.height = Math.max(2, Math.round(plotH));
      const bctx = barCanvas.getContext("2d");
      if (bctx) {
        const bimg = bctx.createImageData(1, barCanvas.height);
        for (let py = 0; py < barCanvas.height; py++) {
          const t = 1 - py / Math.max(1, barCanvas.height - 1);
          const [r, g, b] = sampleFourierLut(colormap, t);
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

      const loDb = Math.min(dbMin, dbMax - 1);
      const hiDb = Math.max(dbMax, loDb + 1);
      const loLin = Math.max(0, Math.min(linearMin, linearMax - 0.001));
      const hiLin = Math.max(loLin + 0.001, linearMax);

      ctx.fillStyle = hslColor(220, 18, 78, 0.95);
      ctx.font = "10px var(--fm-font-mono, monospace)";
      ctx.textAlign = "left";
      ctx.textBaseline = "top";
      ctx.fillText(
        scale === "log" ? `${formatScientificNumber(hiDb, 0)} dB` : formatScientificNumber(hiLin, 2),
        barX + barW + 5,
        padTop,
      );
      ctx.textBaseline = "middle";
      ctx.fillText(
        scale === "log"
          ? `${formatScientificNumber(0.5 * (hiDb + loDb), 0)} dB`
          : formatScientificNumber(0.5 * (hiLin + loLin), 2),
        barX + barW + 5,
        padTop + plotH / 2,
      );
      ctx.textBaseline = "bottom";
      ctx.fillText(
        scale === "log" ? `${formatScientificNumber(loDb, 0)} dB` : formatScientificNumber(loLin, 2),
        barX + barW + 5,
        padTop + plotH,
      );
    }
  }, [
    colormap,
    dbMax,
    dbMin,
    dragBox,
    grid,
    heatmapOffscreen,
    hoverInfo?.nearestMode?.modeIndex,
    referenceCurve,
    secondaryReferenceCurves,
    linearMax,
    linearMin,
    scale,
    selectedMode,
    showColorbar,
    showGrid,
    showK0Line,
    showPeaks,
    viewFMax,
    viewFMin,
    viewKMax,
    viewKMin,
  ]);

  const paintRef = useRef(paint);
  useEffect(() => {
    paintRef.current = paint;
    paint();
  }, [paint]);

  useEffect(() => {
    const host = hostRef.current;
    if (!host || typeof ResizeObserver !== "function") return;
    let raf = 0;
    const ro = new ResizeObserver(() => {
      cancelAnimationFrame(raf);
      raf = requestAnimationFrame(() => paintRef.current());
    });
    ro.observe(host);
    return () => {
      cancelAnimationFrame(raf);
      ro.disconnect();
    };
  }, [isSinglePointK]);

  const mapPointerToPhysical = useCallback(
    (clientX: number, clientY: number) => {
      const canvas = canvasRef.current;
      if (!canvas) return null;
      const rect = canvas.getBoundingClientRect();
      const layout = computePlotLayout(rect.width, showColorbar);
      const localX = clientX - rect.left;
      const localY = clientY - rect.top;
      const rx = (localX - layout.padLeft) / layout.plotW;
      const ry = 1 - (localY - layout.padTop) / layout.plotH;
      const inPlot = rx >= 0 && rx <= 1 && ry >= 0 && ry <= 1;
      const clampedRx = Math.max(0, Math.min(1, rx));
      const clampedRy = Math.max(0, Math.min(1, ry));
      const k = viewKMin + clampedRx * (viewKMax - viewKMin);
      const f = viewFMin + clampedRy * (viewFMax - viewFMin);
      return { localX, localY, rx: clampedRx, ry: clampedRy, inPlot, k, f, layout };
    },
    [showColorbar, viewFMax, viewFMin, viewKMax, viewKMin],
  );

  const projectionAxis = useMemo(
    () => direction
      ? classifyWavevectorAxis(direction[0], direction[1], direction[2])
      : { axisLabel: "k-path s" as const, axisUnit: [0, 0, 0] as const },
    [direction],
  );

  const queryAtK = useFourierModeQuery(api, activeSource, payload, effectiveComponent);
  const queryContext = useMemo(
    () => ({ payload, source: activeSource, component: effectiveComponent }),
    [payload, activeSource, effectiveComponent],
  );
  const [queryNotice, setQueryNotice] = useState<{
    context: typeof queryContext;
    message: string;
  } | null>(null);
  const showQueryNotice = useCallback(
    (message: string) => setQueryNotice({ context: queryContext, message }),
    [queryContext],
  );
  const visibleQueryNotice =
    queryNotice?.context === queryContext ? queryNotice.message : "";
  type QueryResult = NonNullable<Awaited<ReturnType<NonNullable<typeof queryAtK>>>>;
  const [queried, setQueried] = useState<{ result: QueryResult; source: typeof activeSource;
    spectrum: typeof payload; component: string } | null>(null);
  const pickRevision = useRef(0);
  const selectRankedMode = (mode: SelectedFourierMode) => {
    const revision = ++pickRevision.current;
    const commit = (selection: SelectedFourierMode) => {
      dispersionModuleStore.setSelectedFourierMode(selection);
      syncFourierModeFieldSelection(selection, analysisContext, { expectedGenerationId: payload.generationId });
    };
    if (mode.fieldAvailable !== undefined || !queryAtK || !mode.kVectorRadPerM) {
      commit(mode);
      return;
    }
    const frequencyHz = mode.frequencyGHz * 1e9;
    // Allow roundoff from Hz -> GHz -> Hz when selecting a legacy spectrum row.
    const delta = Math.max(1e-6, frequencyHz * Number.EPSILON * 4);
    setQueryNotice(null);
    void queryAtK(mode.kVectorRadPerM, frequencyHz - delta, frequencyHz + delta)
      .then((result) => {
        if (!result || revision !== pickRevision.current) return;
        const candidate = result.candidates.find((item) => item.mode_index === mode.modeIndex);
        if (!candidate) {
          showQueryNotice("The selected mode is absent from the queried spectrum.");
          return;
        }
        commit({ ...mode, fieldAvailable: candidate.field_available, phaseAlignmentRad: candidate.phase_alignment_rad,
          runId: result.run_id ?? mode.runId, generationId: result.generation_id ?? mode.generationId });
      }).catch(() => {
        if (revision === pickRevision.current) showQueryNotice("Could not retrieve the selected mode.");
      });
  };
  const findNearestModeAt = useCallback(
    (k: number, f: number): SelectedFourierMode | null =>
      pickNearestFourierMode(grid, k, f, {
        payload,
        viewKMin,
        viewKMax,
        viewFMin,
        viewFMax,
        axisLabel: projectionAxis.axisLabel,
        axisUnit: projectionAxis.axisUnit,
      }),
    [grid, payload, projectionAxis, viewFMax, viewFMin, viewKMax, viewKMin],
  );

  const handlePointerDown = useCallback(
    (event: ReactPointerEvent<HTMLCanvasElement>) => {
      if (event.button !== 0 || event.isPrimary === false) return;
      const hit = mapPointerToPhysical(event.clientX, event.clientY);
      if (!hit || !hit.inPlot) return;
      event.currentTarget.setPointerCapture?.(event.pointerId);
      setDragBox({
        startX: hit.localX,
        startY: hit.localY,
        curX: hit.localX,
        curY: hit.localY,
      });
    },
    [mapPointerToPhysical],
  );

  const handlePointerMove = useCallback(
    (event: ReactPointerEvent<HTMLCanvasElement>) => {
      if (event.isPrimary === false) return;
      const hit = mapPointerToPhysical(event.clientX, event.clientY);
      if (!hit) return;
      if (dragBox) {
        setDragBox((prev) =>
          prev
            ? {
                ...prev,
                curX: Math.max(
                  hit.layout.padLeft,
                  Math.min(hit.layout.padLeft + hit.layout.plotW, hit.localX),
                ),
                curY: Math.max(
                  hit.layout.padTop,
                  Math.min(hit.layout.padTop + hit.layout.plotH, hit.localY),
                ),
              }
            : null,
        );
      }
      if (!hit.inPlot) {
        setHoverInfo(null);
        return;
      }
      const gridRy = (hit.f - grid.fMinGHz) / Math.max(1e-6, grid.fMaxGHz - grid.fMinGHz);
      const ik = findFourierPlotColumn(grid.kCellEdgesRadPerUm, hit.k);
      const jf = Math.max(0, Math.min(grid.nF - 1, Math.round(gridRy * (grid.nF - 1))));
      const val = grid.linearValues[ik * grid.nF + jf] ?? 0;
      const nearestMode = showPeaks ? findNearestModeAt(hit.k, hit.f) : null;
      setHoverInfo({
        kRadPerUm: hit.k,
        freqGHz: hit.f,
        normIntensity: val,
        nearestMode,
      });
    },
    [dragBox, findNearestModeAt, grid, mapPointerToPhysical, showPeaks],
  );

  const handlePointerUp = useCallback(
    (event: ReactPointerEvent<HTMLCanvasElement>) => {
      if (!dragBox || event.isPrimary === false) return;
      const hit = mapPointerToPhysical(event.clientX, event.clientY);
      const dx = Math.abs((hit?.localX ?? dragBox.curX) - dragBox.startX);
      const dy = Math.abs((hit?.localY ?? dragBox.curY) - dragBox.startY);
      const box = dragBox;
      setDragBox(null);

      // Drag > 10px: apply interactive box zoom on k and f axes
      if (dx > 10 && dy > 10 && hit) {
        const { padLeft, padTop, plotW, plotH } = hit.layout;
        const x0 = Math.max(padLeft, Math.min(box.startX, hit.localX));
        const x1 = Math.min(padLeft + plotW, Math.max(box.startX, hit.localX));
        const y0 = Math.max(padTop, Math.min(box.startY, hit.localY));
        const y1 = Math.min(padTop + plotH, Math.max(box.startY, hit.localY));
        const k0 = viewKMin + ((x0 - padLeft) / plotW) * (viewKMax - viewKMin);
        const k1 = viewKMin + ((x1 - padLeft) / plotW) * (viewKMax - viewKMin);
        const f1 = viewFMin + (1 - (y0 - padTop) / plotH) * (viewFMax - viewFMin);
        const f0 = viewFMin + (1 - (y1 - padTop) / plotH) * (viewFMax - viewFMin);
        if (k1 - k0 > 0.2 && f1 - f0 > 0.01) {
          dispersionModuleStore.patchState({
            fourierKMinRadPerUm: Number(k0.toFixed(2)),
            fourierKMaxRadPerUm: Number(k1.toFixed(2)),
            fourierFMinGHz: Number(f0.toFixed(3)),
            fourierFMaxGHz: Number(f1.toFixed(3)),
          });
        }
        return;
      }

      // Click: select nearest eigenmode and immediately sync activeResultFieldRef so an
      // already-open 2D/3D spatial split pane updates live to the clicked wavevector mode.
      if (hit && hit.inPlot && (showHeatmap || showPeaks)) {
        setInspectedK(null);
        const nearest = findNearestModeAt(hit.k, hit.f);
        if (!nearest) return;
        const halfWidth = Math.max(broadeningGHz * 2, (viewFMax - viewFMin) * 0.035);
        if (Math.abs(hit.f - nearest.frequencyGHz) > halfWidth) return;
        const peakTolerance = 10 * (viewKMax - viewKMin) / hit.layout.plotW;
        if ((!showHeatmap || !queryAtK) && Math.abs(hit.k - nearest.kCoordRadPerUm) > peakTolerance) return;
        const revision = ++pickRevision.current;
        const commit = (mode: SelectedFourierMode) => {
          dispersionModuleStore.setSelectedFourierMode(mode);
          syncFourierModeFieldSelection(mode, analysisContext, { expectedGenerationId: payload.generationId });
        };
        if (!queryAtK) {
          commit(nearest);
          return;
        }
        const requested = vectorAtPlotCoordinate(showHeatmap ? hit.k : nearest.kCoordRadPerUm);
        setQueryNotice(null);
        void queryAtK(requested, (hit.f - halfWidth) * 1e9, (hit.f + halfWidth) * 1e9)
          .then((result) => {
            if (!result || revision !== pickRevision.current) return;
            const candidate = result.candidates[0];
            if (!candidate) {
              showQueryNotice("No mode in the selected frequency window.");
              return;
            }
            const [kx, ky, kz] = result.resolved_k_rad_per_m;
            if (kx == null || ky == null || kz == null) return;
            const resolved = plotCoordinateOfVector([kx, ky, kz]);
            const sampling = result.sampling_mode;
            if (sampling !== "exact_grid_sample" && sampling !== "exact_from_mode_fields" && sampling !== "nearest_grid_sample") return;
            setQueried({ result, spectrum: payload, source: activeSource, component: effectiveComponent });
            commit({
              modeIndex: candidate.mode_index, modeId: candidate.mode_id,
              frequencyGHz: candidate.frequency_hz * 1e-9, peakIntensity: candidate.weight,
              axisLabel: projectionAxis.axisLabel, kCoordRadPerUm: resolved,
              kVectorRadPerM: [kx, ky, kz], requestedKRadPerM: requested, samplingMode: sampling,
              fieldAvailable: candidate.field_available, phaseAlignmentRad: candidate.phase_alignment_rad,
              runId: result.run_id ?? payload.runId, generationId: result.generation_id ?? payload.generationId,
              stageId: payload.stageId,
            });
          })
          .catch(() => {
            if (revision === pickRevision.current) showQueryNotice("Could not retrieve modes at the selected wavevector.");
          });

      }
    },
    [
      analysisContext,
      dragBox,
      queryAtK, payload, activeSource, effectiveComponent, projectionAxis.axisLabel, broadeningGHz,
      plotCoordinateOfVector, vectorAtPlotCoordinate, showHeatmap, showPeaks,
      findNearestModeAt,
      mapPointerToPhysical,
      showQueryNotice,
      viewFMax,
      viewFMin,
      viewKMax,
      viewKMin,
    ],
  );

  const handleExportPng = useCallback(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const url = canvas.toDataURL("image/png");
    const a = document.createElement("a");
    a.href = url;
    a.download = `dispersion-spectrum-${effectiveComponent}-${colormap}.png`;
    a.click();
  }, [colormap, effectiveComponent]);

  const handleExportCsv = useCallback(() => {
    const rows = ["mode_index,frequency_ghz,k_peak_rad_per_um,peak_intensity"];
    for (const pk of grid.modePeaks) {
      rows.push(
        `${pk.modeIndex},${pk.frequencyGHz.toFixed(6)},${pk.kCoordRadPerUm.toFixed(6)},${pk.peakIntensity.toExponential(6)}`,
      );
    }
    downloadFourierExport(
      new Blob([rows.join("\n")], { type: "text/csv;charset=utf-8" }),
      `dispersion-mode-peaks-${effectiveComponent}.csv`,
    );
  }, [effectiveComponent, grid.modePeaks]);

  const savedModeAvailability = getSavedModeAvailabilityForActiveRun(activeSource);
  const selectedModeSaved = selectedMode
    ? resolveFourierModeFieldAvailability(selectedMode, savedModeAvailability)
    : null;
  const spectrumOnlyDisabled = selectedModeSaved !== true;
  const spectrumOnlyReason = selectedModeSaved === false
    ? "Only the spectrum was saved for this mode."
    : "Saved spatial field availability is unknown.";

  const handleExportData = () => {
    const data = {
      schemaVersion: "fullmag.fourier-plot-export.v1",
      spectrum: payload,
      renderedPlot: {
        component: effectiveComponent,
        kernel,
        kernelWidthGHz: broadeningGHz,
        kernelWidthMeaning: kernel === "gaussian" ? "sigma" : "half_width_at_half_maximum",
        normalization: "maximum intensity over the rendered grid",
        frequencyBins: freqBins,
        missingComponentModeCount: grid.missingComponentModeCount,
        scale,
        colorMap: colormap,
        colorRange: scale === "log" ? [dbMin, dbMax] : [linearMin, linearMax],
        kViewRangeRadPerUm: [viewKMin, viewKMax],
        frequencyViewRangeGHz: [viewFMin, viewFMax],
        kCoordinatesKind: grid.kCoordinatesKind,
        kAxisRadPerUm: grid.kAxisRadPerUm,
        kCellEdgesRadPerUm: grid.kCellEdgesRadPerUm,
        kVectorsRadPerM: grid.kVectorsRadPerM,
        renderHeatmap: showHeatmap,
        renderPeaks: showPeaks,
        renderColorbar: showColorbar,
        renderGrid: showGrid,
        renderKZero: showK0Line && grid.kCoordinatesKind === "signed_projection",
        analyticalReference: referenceCurve.length ? { material, physicsRegime } : null,
      },
    };
    downloadFourierExport(
      new Blob([JSON.stringify(data)], { type: "application/json" }),
      `dispersion-spectrum-${effectiveComponent}.json`,
    );
  };

  const inspectedIndex = inspectedK?.payload === payload ? inspectedK.index : null;
  const activeKTargetRadPerM = useMemo<readonly [number, number, number]>(() => {
    if (inspectedIndex !== null) return grid.kVectorsRadPerM[inspectedIndex]!;
    if (selectedMode?.kVectorRadPerM) return selectedMode.kVectorRadPerM;
    if (selectedMode) return vectorAtPlotCoordinate(selectedMode.kCoordRadPerUm);
    return payload.kVectorsRadPerM[0] ?? [0, 0, 0];
  }, [grid.kVectorsRadPerM, inspectedIndex, payload.kVectorsRadPerM, selectedMode, vectorAtPlotCoordinate]);

  const gridRanking = useMemo(
    () =>
      rankFourierModesAtK(payload, activeKTargetRadPerM, {
        component: effectiveComponent,
      }),
    [activeKTargetRadPerM, effectiveComponent, payload],
  );

  const queryResult = inspectedIndex === null && queried?.spectrum === payload && queried.source === activeSource &&
    queried.component === effectiveComponent && selectedMode?.requestedKRadPerM &&
    queried.result.requested_k_rad_per_m.every((v, i) => v === selectedMode.requestedKRadPerM?.[i])
    ? queried.result : null;
  const kRanking = queryResult && selectedMode?.samplingMode && selectedMode.kVectorRadPerM
    ? {
      samplingMode: selectedMode.samplingMode,
      resolvedKRadPerM: selectedMode.kVectorRadPerM,
      candidates: queryResult.candidates.map((c) => ({
        modeIndex: c.mode_index, modeId: c.mode_id, frequencyGHz: c.frequency_hz * 1e-9,
        weight: c.weight, clusterSize: c.cluster_size, fieldAvailable: c.field_available,
        phaseAlignmentRad: c.phase_alignment_rad,
      })),
    } : gridRanking;

  return (
    <section
      className="fm-analysis-plots__panel"
      aria-label="Simulated FEM Dispersion Relation Spectrum I(k, f)"
      data-testid="fourier-dispersion-spectrum-card"
      style={{ display: "flex", flexDirection: "column", minInlineSize: 0 }}
    >
      {visibleQueryNotice && <span role="status">{visibleQueryNotice}</span>}
      <header
        className="fm-analysis-plots__header"
        style={{ flexWrap: "wrap", gap: "var(--fm-space-2)" }}
      >
        <div
          style={{
            display: "flex",
            flexWrap: "wrap",
            alignItems: "center",
            gap: "var(--fm-space-2)",
            minInlineSize: 0,
          }}
        >
          <h3>
            Dispersion Relation Spectrum{" "}
            <span style={{ fontFamily: "var(--fm-font-symbol)", fontStyle: "italic" }}>
              I(k, f)
            </span>
          </h3>
          <Badge variant="accent">SIMULATED FEM FOURIER</Badge>
          <Badge variant="secondary">Spatial mode projection</Badge>
          <Badge variant="secondary">{payload.modes.length} modes</Badge>
          <Badge variant="secondary">
            {payload.normalization ?? payload.weighting}
          </Badge>
          {spectrumSampleCount === 1 ? (
            <Badge variant="secondary">
              {kProjectionCount} projection samples of one eigensolve sample
            </Badge>
          ) : null}
        </div>

        <div
          style={{
            display: "flex",
            alignItems: "center",
            gap: "var(--fm-space-2)",
            flexWrap: "wrap",
          }}
        >
          <SegmentedControl
            aria-label="Intensity scale"
            options={SCALE_OPTIONS}
            value={scale}
            onValueChange={(next) => dispersionModuleStore.patchState({ fourierScale: next })}
          />
          <SegmentedControl
            aria-label="Spectral lineshape kernel"
            options={KERNEL_OPTIONS}
            value={kernel}
            onValueChange={(next) => dispersionModuleStore.patchState({ fourierKernel: next })}
          />
          {componentOptions.length > 1 && (
            <SegmentedControl
              aria-label="Magnetization component"
              options={componentOptions}
              value={effectiveComponent}
              onValueChange={(next) =>
                dispersionModuleStore.patchState({ fourierComponent: next })
              }
            />
          )}
          <div
            style={{
              display: "inline-flex",
              alignItems: "center",
              gap: "var(--fm-space-1)",
              minWidth: 132,
            }}
          >
            <span style={{ fontSize: "var(--fm-font-size-xs)", color: "var(--fm-text-muted)" }}>
              {kernel === "gaussian" ? "σ" : "HWHM"}
            </span>
            <Slider
              aria-label={kernel === "gaussian" ? "Gaussian sigma (GHz)" : "Lorentzian HWHM (GHz)"}
              min={0.005}
              max={0.2}
              step={0.005}
              value={[broadeningGHz]}
              onValueChange={(vals) => {
                const v = vals[0];
                if (v !== undefined) {
                  dispersionModuleStore.patchState({ fourierBroadeningGHz: v });
                }
              }}
            />
            <span
              style={{
                fontSize: "var(--fm-font-size-xs)",
                fontVariantNumeric: "tabular-nums",
              }}
            >
              {formatScientificNumber(broadeningGHz, 3, "GHz")}
            </span>
          </div>
          <label
            style={{
              display: "inline-flex",
              alignItems: "center",
              gap: 6,
              fontSize: "var(--fm-font-size-xs)",
            }}
          >
            <span>Analytical model</span>
            <Switch
              checked={showOverlay}
              onCheckedChange={(v) => analysisContext.setAnalyticOverlayEnabled(v)}
              aria-label="Toggle analytical model"
            />
          </label>
          {!isSinglePointK && (
            <Button
              type="button"
              size="sm"
              variant={showHeatmap ? "secondary" : "ghost"}
              aria-pressed={showHeatmap}
              onClick={() => dispersionModuleStore.patchState({ fourierShowHeatmap: !showHeatmap })}
            >
              Heatmap
            </Button>
          )}
          <label
            style={{
              display: "inline-flex",
              alignItems: "center",
              gap: 6,
              fontSize: "var(--fm-font-size-xs)",
            }}
          >
            <span>Peaks</span>
            <Switch
              checked={showPeaks}
              onCheckedChange={(v) => dispersionModuleStore.patchState({ fourierShowPeaks: v })}
              aria-label="Toggle discrete eigenmode peaks"
            />
          </label>
          {isZoomed ? (
            <Button
              aria-label="Reset axis zoom to auto range"
              onClick={() => dispersionModuleStore.resetFourierPlotRanges()}
              size="sm"
              title="Reset zoom (or double-click plot)"
              variant="secondary"
            >
              <RotateCcw aria-hidden="true" size={12} />
              <span>Reset Zoom</span>
            </Button>
          ) : null}
          <Button
            aria-label="Export dispersion plot as PNG"
            disabled={isSinglePointK}
            onClick={handleExportPng}
            size="sm"
            title="Export dispersion plot as PNG"
            variant="ghost"
          >
            <Camera aria-hidden="true" size={12} />
            <span>PNG</span>
          </Button>
          <Button
            aria-label="Export dispersion mode peaks as CSV"
            onClick={handleExportCsv}
            size="sm"
            title="Export mode peaks as CSV"
            variant="ghost"
          >
            <Download aria-hidden="true" size={12} />
            <span>CSV</span>
          </Button>
          <Button
            aria-label="Export Fourier spectrum data and plot settings as JSON"
            onClick={handleExportData}
            size="sm"
            variant="ghost"
          >
            <Download aria-hidden="true" size={12} />
            <span>Data</span>
          </Button>
        </div>
      </header>

      {grid.missingComponentModeCount > 0 && (
        <p role="status" className="fm-analysis-plots__physical-context">
          {grid.missingComponentModeCount} of {payload.modes.length} modes have no saved {effectiveComponent} intensity.
        </p>
      )}

      {payload.spectrumTruncatedByModeCount && (
        <p
          role="status"
          data-testid="fourier-mode-truncation-warning"
          className="fm-analysis-plots__physical-context"
          style={{ color: "var(--fm-warning-text)" }}
        >
          Spectrum truncated by mode budget ({payload.solvedModeCount ?? payload.modes.length}
          {payload.requestedModeCount != null ? ` / ${payload.requestedModeCount}` : ""} modes solved
          {payload.highestModeFrequencyHz != null && payload.windowFrequencyMaxHz != null
            ? ` up to ${(payload.highestModeFrequencyHz * 1e-9).toFixed(2)} GHz below the ${(payload.windowFrequencyMaxHz * 1e-9).toFixed(2)} GHz window ceiling`
            : ""}); higher-k branches above this frequency require a larger mode count or sub-windows.
        </p>
      )}

      {!isSinglePointK && showOverlay && !referenceAvailable && (
        <p className="fm-analysis-plots__physical-context">
          {grid.kCoordinatesKind === "path_arclength"
            ? "The analytical overlay requires a straight, in-plane wavevector cut."
            : "Set the in-plane reference azimuth in Spin-Wave Model to align the analytical overlay."}
        </p>
      )}

      {isSinglePointK && kRanking ? (
        <div
          aria-label="Single wavevector mode candidate list"
          data-testid="fourier-single-point-list"
          style={{
            display: "flex",
            flexDirection: "column",
            gap: "var(--fm-space-1-5)",
            padding: "var(--fm-space-2-5)",
            fontSize: "var(--fm-font-size-xs)",
            fontVariantNumeric: "tabular-nums",
          }}
        >
          <div style={{ display: "flex", flexWrap: "wrap", gap: "var(--fm-space-2)", alignItems: "center" }}>
            <Badge variant="accent">Single-k projection</Badge>
            <span>
              k = ({(kRanking.resolvedKRadPerM[0] * 1e-6).toFixed(2)},{" "}
              {(kRanking.resolvedKRadPerM[1] * 1e-6).toFixed(2)},{" "}
              {(kRanking.resolvedKRadPerM[2] * 1e-6).toFixed(2)}) rad/μm
            </span>
            <Badge variant="secondary">{kRanking.samplingMode}</Badge>
          </div>
          <div style={{ display: "flex", flexWrap: "wrap", gap: "var(--fm-space-1-5)" }}>
            {kRanking.candidates.map((cand) => (
              <Button
                key={cand.modeId}
                onClick={() => {
                  const next: SelectedFourierMode = {
                    modeIndex: cand.modeIndex,
                    modeId: cand.modeId,
                    frequencyGHz: cand.frequencyGHz,
                    kCoordRadPerUm: plotCoordinateOfVector(kRanking.resolvedKRadPerM),
                    axisLabel: projectionAxis.axisLabel,
                    peakIntensity: cand.weight,
                    kVectorRadPerM: kRanking.resolvedKRadPerM,
                    fieldAvailable: cand.fieldAvailable,
                    phaseAlignmentRad: cand.phaseAlignmentRad,
                    samplingMode: kRanking.samplingMode,
                    ...(payload.runId ? { runId: payload.runId } : {}),
                    ...(payload.generationId ? { generationId: payload.generationId } : {}),
                    ...(payload.stageId ? { stageId: payload.stageId } : {}),
                  };
                  selectRankedMode(next);
                }}
                size="sm"
                variant={selectedMode?.modeIndex === cand.modeIndex ? "primary" : "secondary"}
              >
                <span>
                  {cand.modeId} · {cand.frequencyGHz.toFixed(3)} GHz
                  {cand.clusterSize > 1 ? ` · frequency group ×${cand.clusterSize}` : ""}
                  {cand.fieldAvailable === false ? " [no 3D field]" : ""}
                </span>
              </Button>
            ))}
          </div>
        </div>
      ) : (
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
            aria-label="Interactive 2D finite-sample FEM dispersion spectrum heatmap I(k, f). Click a mode to inspect and jump to 2D/3D visualization; drag to zoom; double-click to reset."
            onDoubleClick={() => dispersionModuleStore.resetFourierPlotRanges()}
            onPointerDown={handlePointerDown}
            onPointerLeave={() => setHoverInfo(null)}
            onPointerMove={handlePointerMove}
            onPointerUp={handlePointerUp}
            onLostPointerCapture={() => setDragBox(null)}
            onPointerCancel={() => {
              setHoverInfo(null);
              setDragBox(null);
            }}
            style={{
              position: "absolute",
              inset: 0,
              width: "100%",
              height: "100%",
              display: "block",
              touchAction: "pan-y",
              cursor: dragBox ? "zoom-in" : "crosshair",
            }}
          />
        </div>
      )}

      {/* Selected Mode Action Strip: 1-click jump from Dispersion to 2D / 3D / Eigensolve / A-B */}
      {selectedMode ? (
        <div
          aria-label="Selected dispersion mode actions"
          data-testid="dispersion-selected-mode-bar"
          style={{
            display: "flex",
            flexWrap: "wrap",
            alignItems: "center",
            justifyContent: "space-between",
            gap: "var(--fm-space-2)",
            padding: "var(--fm-space-1-5) var(--fm-space-2-5)",
            borderTop: "1px solid var(--fm-border-subtle)",
            background:
              "color-mix(in oklab, var(--fm-analyze-accent) 10%, var(--fm-bg-panel))",
            fontSize: "var(--fm-font-size-xs)",
            fontVariantNumeric: "tabular-nums",
          }}
        >
          <div
            style={{
              display: "flex",
              flexWrap: "wrap",
              alignItems: "center",
              gap: "var(--fm-space-2)",
              minInlineSize: 0,
            }}
          >
            <Badge variant="accent">Mode #{selectedMode.modeIndex + 1}</Badge>
            <strong>{formatScientificNumber(selectedMode.frequencyGHz, 3, "GHz")}</strong>
            {!isSinglePointK && (
              <span style={{ color: "var(--fm-text-secondary)" }}>
                {selectedMode.isSymmetricStandingWave
                  ? `${selectedMode.axisLabel ?? "k"} = ±${Math.abs(selectedMode.kCoordRadPerUm).toFixed(2)}\u2009rad/μm`
                  : `${selectedMode.axisLabel ?? "k"} = ${formatScientificNumber(selectedMode.kCoordRadPerUm, 2, "rad/μm")}`}
              </span>
            )}
            {selectedMode.kVectorRadPerM && (
              <span>k = ({selectedMode.kVectorRadPerM.map((v) => (v * 1e-6).toFixed(2)).join(", ")}) rad/μm</span>
            )}
            {selectedMode.samplingMode === "nearest_grid_sample" && selectedMode.requestedKRadPerM && (
              <span>Requested k ({selectedMode.requestedKRadPerM.map((v) => (v * 1e-6).toFixed(2)).join(", ")}) rad/μm</span>
            )}
            {selectedMode.isSymmetricStandingWave ? (
              <Badge variant="secondary">Standing mode (±k twin)</Badge>
            ) : null}
            {selectedModeSaved === false ? (
              <Badge variant="warning">
                {selectedMode.fieldAvailable === false
                  ? "Spectrum only (3D field unavailable)"
                  : savedModeAvailability.summaryLabel === "none"
                    ? "Spectrum only (no 3D fields at this sample)"
                    : `Spectrum only (3D saved: ${savedModeAvailability.summaryLabel})`}
              </Badge>
            ) : selectedModeSaved === true ? (
              <Badge variant="success">3D Field Ready</Badge>
            ) : (
              <Badge variant="secondary">3D field availability unknown</Badge>
            )}
            {kRanking ? (
              <Badge variant="secondary">
                {selectedMode.samplingMode === "exact_from_mode_fields" ? "Exact k from mode fields"
                  : (selectedMode.samplingMode ?? kRanking.samplingMode) === "exact_grid_sample" ? "Exact grid k"
                  : "Nearest grid sample"}
              </Badge>
            ) : null}
          </div>

          <div
            style={{
              display: "flex",
              flexWrap: "wrap",
              alignItems: "center",
              gap: "var(--fm-space-1)",
            }}
          >
            <Button
              disabled={spectrumOnlyDisabled}
              onClick={() =>
                jumpToFourierModeVisualization(selectedMode, "split-2d", analysisContext)
              }
              size="sm"
              title={
                spectrumOnlyDisabled
                  ? spectrumOnlyReason
                  : "Open selected mode in 2D split beside dispersion"
              }
              variant="primary"
            >
              <Layers aria-hidden="true" size={12} />
              <span>+2D</span>
            </Button>
            <Button
              disabled={spectrumOnlyDisabled}
              onClick={() =>
                jumpToFourierModeVisualization(selectedMode, "split-3d", analysisContext)
              }
              size="sm"
              title={
                spectrumOnlyDisabled
                  ? spectrumOnlyReason
                  : "Open selected mode in 3D split beside dispersion"
              }
              variant="secondary"
            >
              <Box aria-hidden="true" size={12} />
              <span>+3D</span>
            </Button>
            <Button
              disabled={spectrumOnlyDisabled}
              onClick={() =>
                jumpToFourierModeVisualization(selectedMode, "pin-b", analysisContext)
              }
              size="sm"
              title={
                spectrumOnlyDisabled
                  ? spectrumOnlyReason
                  : "Pin as Mode B for side-by-side A/B comparison"
              }
              variant="secondary"
            >
              <Columns2 aria-hidden="true" size={12} />
              <span>Pin B</span>
            </Button>
            <Button
              onClick={() =>
                jumpToFourierModeVisualization(selectedMode, "eigensolve", analysisContext)
              }
              size="sm"
              title="Jump to this mode in Eigensolve workbench"
              variant="ghost"
            >
              <ExternalLink aria-hidden="true" size={12} />
              <span>Eigensolve</span>
            </Button>
            <Button
              aria-label="Clear selected mode"
              onClick={() => { pickRevision.current++; dispersionModuleStore.setSelectedFourierMode(null); }}
              size="sm"
              title="Clear selected mode"
              variant="ghost"
            >
              <X aria-hidden="true" size={12} />
            </Button>
          </div>
        </div>
      ) : null}

      {!isSinglePointK && kRanking && (
        <div
          aria-label="Sampled Fourier modes"
          className="fm-analysis-plots__physical-context"
          data-testid="fourier-k-candidates-strip"
        >
          <label>
            k sample{" "}
            <select
              aria-label="Wavevector sample"
              className="fm-analysis-plots__select"
              value={inspectedIndex ?? findFourierPlotColumn(grid.kCellEdgesRadPerUm, plotCoordinateOfVector(kRanking.resolvedKRadPerM))}
              onChange={(event) => {
                setInspectedK({ payload, index: Number(event.target.value) });
              }}
            >
              {grid.kVectorsRadPerM.map((vector, index) => (
                <option key={index} value={index}>
                  {formatScientificNumber(grid.kAxisRadPerUm[index]!, 3, "rad/μm")} · ({vector.map((v) => (v * 1e-6).toFixed(2)).join(", ")})
                </option>
              ))}
            </select>
          </label>
          <label>
            Mode{" "}
            <select
              aria-label="Fourier mode at sampled wavevector"
              className="fm-analysis-plots__select"
              value=""
              onChange={(event) => {
                const candidate = kRanking.candidates.find((mode) => mode.modeId === event.target.value);
                if (!candidate) return;
                selectRankedMode({
                  modeIndex: candidate.modeIndex,
                  modeId: candidate.modeId,
                  frequencyGHz: candidate.frequencyGHz,
                  kCoordRadPerUm: plotCoordinateOfVector(kRanking.resolvedKRadPerM),
                  axisLabel: projectionAxis.axisLabel,
                  peakIntensity: candidate.weight,
                  kVectorRadPerM: kRanking.resolvedKRadPerM,
                  fieldAvailable: candidate.fieldAvailable,
                  phaseAlignmentRad: candidate.phaseAlignmentRad,
                  samplingMode: kRanking.samplingMode,
                  runId: payload.runId,
                  generationId: payload.generationId,
                  stageId: payload.stageId,
                });
              }}
            >
              <option value="">Select mode</option>
              {kRanking.candidates.map((candidate) => (
                <option key={candidate.modeId} value={candidate.modeId}>
                  {candidate.modeId} · {candidate.frequencyGHz.toFixed(3)} GHz
                  {candidate.clusterSize > 1 ? ` · frequency group ×${candidate.clusterSize}` : ""}
                  {candidate.fieldAvailable === false ? " · no field" : ""}
                </option>
              ))}
            </select>
          </label>
        </div>
      )}

      <footer
        className="fm-analysis-plots__physical-context"
        style={{ fontVariantNumeric: "tabular-nums", justifyContent: "space-between" }}
      >
        <span>
          Weighting: <strong>{payload.weighting}</strong> · {grid.kCoordinatesKind === "path_arclength" ? "s" : "k"} ∈ [
          {formatScientificNumber(viewKMin, 1)},{" "}
          {formatScientificNumber(viewKMax, 1)}] rad/μm · f ∈ [
          {formatScientificNumber(viewFMin, 2)},{" "}
          {formatScientificNumber(viewFMax, 2)}] GHz
        </span>
        <span>
          {hoverInfo ? (
            <>
              {grid.kCoordinatesKind === "path_arclength" ? "s" : "k"} = {formatScientificNumber(hoverInfo.kRadPerUm, 2, "rad/μm")} · f ={" "}
              {formatScientificNumber(hoverInfo.freqGHz, 3, "GHz")}
              {showHeatmap && (scale === "log"
                ? ` · ${hoverInfo.normIntensity > 0 ? (10 * Math.log10(hoverInfo.normIntensity)).toFixed(1) : "−∞"} dB`
                : ` · I/Imax = ${hoverInfo.normIntensity.toPrecision(3)}`)}
              {" · nearest mode #"}
              {hoverInfo.nearestMode ? hoverInfo.nearestMode.modeIndex + 1 : "—"} (
              {hoverInfo.nearestMode
                ? formatScientificNumber(hoverInfo.nearestMode.frequencyGHz, 3, "GHz")
                : "—"}
              ) · Click to inspect · Drag to zoom
            </>
          ) : (
            <>
              Click any mode to inspect 2D/3D · Drag to zoom · Double-click to reset
            </>
          )}
        </span>
      </footer>
    </section>
  );
}

"use client";

import { RotateCcw, ZoomIn, ZoomOut } from "lucide-react";
import {
  useEffect,
  useMemo,
  useRef,
  useState,
  type JSX,
  type PointerEvent,
} from "react";

import { resolveScientificChartPalette } from "@/shared/charts/ScientificEChart";
import { useThemeRevision } from "@/shared/charts/useThemeRevision";
import {
  buildAnalyticalSurface3DScene,
  type AnalyticalSurface3DCamera,
  type EvaluatedGrid2DDto,
} from "@/shared/domain/analysis/analyticalStudyModel";
import { Button } from "@/shared/ui/Button";
import { Switch } from "@/shared/ui/Switch";
import { cn } from "@/shared/utils/className";

export interface AnalyticalSurface3DCanvasProps {
  readonly grid: EvaluatedGrid2DDto;
  readonly xLabel: string;
  readonly xUnitSi: string;
  readonly yLabel: string;
  readonly yUnitSi: string;
  readonly zLabel: string;
  readonly zUnitSi: string;
  readonly className?: string;
}

const DEFAULT_CAMERA: AnalyticalSurface3DCamera = {
  azimuthDeg: -38,
  elevationDeg: 28,
  zoom: 1,
};

function interpolateRgbColors(
  stops: readonly string[],
  t: number,
): string {
  const clamped = Math.max(0, Math.min(1, t));
  if (stops.length === 0) return "currentColor";
  if (stops.length === 1) return stops[0]!;
  const scaled = clamped * (stops.length - 1);
  const idx = Math.min(stops.length - 2, Math.floor(scaled));
  const frac = scaled - idx;
  const parseRgb = (css: string): [number, number, number] | null => {
    const m = css.match(/(\d+(?:\.\d+)?)\D+(\d+(?:\.\d+)?)\D+(\d+(?:\.\d+)?)/);
    if (!m) return null;
    return [Number(m[1]), Number(m[2]), Number(m[3])];
  };
  const a = parseRgb(stops[idx]!);
  const b = parseRgb(stops[idx + 1]!);
  if (!a || !b) return stops[idx]!;
  const r = Math.round(a[0] + (b[0] - a[0]) * frac);
  const g = Math.round(a[1] + (b[1] - a[1]) * frac);
  const bl = Math.round(a[2] + (b[2] - a[2]) * frac);
  return `rgb(${r} ${g} ${bl})`;
}

/**
 * Pure Canvas2D Z-sorted 3D surface renderer for ANY analytical `surface2_d` grid
 * (`f(kx, ky)` etc.) — strictly 0 WebGL contexts, resolved `--fm-*` theme tokens
 * (Catppuccin Mocha & Latte), drag-to-orbit, and zoom controls.
 */
export function AnalyticalSurface3DCanvas({
  grid,
  xLabel,
  xUnitSi,
  yLabel,
  yUnitSi,
  zLabel,
  zUnitSi,
  className,
}: AnalyticalSurface3DCanvasProps): JSX.Element {
  const hostRef = useRef<HTMLDivElement | null>(null);
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const themeRevision = useThemeRevision();
  const [size, setSize] = useState({ width: 520, height: 320 });
  const [camera, setCamera] = useState<AnalyticalSurface3DCamera>(DEFAULT_CAMERA);
  const [showMeshLines, setShowMeshLines] = useState(true);
  const dragRef = useRef<{
    active: boolean;
    startX: number;
    startY: number;
    startAz: number;
    startEl: number;
  }>({
    active: false,
    startX: 0,
    startY: 0,
    startAz: DEFAULT_CAMERA.azimuthDeg,
    startEl: DEFAULT_CAMERA.elevationDeg,
  });

  useEffect(() => {
    const host = hostRef.current;
    if (!host || typeof ResizeObserver !== "function") return;
    const observer = new ResizeObserver((entries) => {
      const rect = entries[0]?.contentRect;
      if (!rect || rect.width <= 0 || rect.height <= 0) return;
      const w = Math.round(rect.width);
      const h = Math.round(rect.height);
      setSize((prev) => (prev.width === w && prev.height === h ? prev : { width: w, height: h }));
    });
    observer.observe(host);
    return () => observer.disconnect();
  }, []);

  const scene = useMemo(
    () => buildAnalyticalSurface3DScene(grid, size.width, size.height, camera),
    [camera, grid, size.height, size.width],
  );

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas || typeof canvas.getContext !== "function") return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    const palette = resolveScientificChartPalette(canvas);
    const dpr = typeof window !== "undefined" ? Math.min(2, window.devicePixelRatio || 1) : 1;
    canvas.width = Math.max(1, Math.round(size.width * dpr));
    canvas.height = Math.max(1, Math.round(size.height * dpr));
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);

    ctx.fillStyle = palette.panelBackground;
    ctx.fillRect(0, 0, size.width, size.height);

    const colorStops = [
      palette.series[0] ?? palette.accent,
      palette.series[1] ?? palette.live,
      palette.series[2] ?? palette.success,
      palette.series[6] ?? palette.warning,
      palette.series[5] ?? palette.danger,
    ];

    for (const quad of scene.quads) {
      ctx.beginPath();
      ctx.moveTo(quad.points[0][0], quad.points[0][1]);
      ctx.lineTo(quad.points[1][0], quad.points[1][1]);
      ctx.lineTo(quad.points[2][0], quad.points[2][1]);
      ctx.lineTo(quad.points[3][0], quad.points[3][1]);
      ctx.closePath();
      ctx.fillStyle = interpolateRgbColors(colorStops, quad.normalizedZ);
      ctx.fill();
      if (showMeshLines) {
        ctx.strokeStyle = palette.borderSubtle;
        ctx.lineWidth = 0.65;
        ctx.stroke();
      }
    }

    ctx.fillStyle = palette.textSecondary;
    ctx.font = `11px ${palette.fontFamily}`;
    ctx.fillText(
      `${zLabel} [${zUnitSi}]: ${scene.zMin.toExponential(2)} … ${scene.zMax.toExponential(2)}`,
      12,
      20,
    );
    ctx.fillStyle = palette.textMuted;
    ctx.fillText(
      `X: ${xLabel} [${xUnitSi}] · Y: ${yLabel} [${yUnitSi}]`,
      12,
      size.height - 12,
    );
  }, [scene, showMeshLines, size.height, size.width, themeRevision, xLabel, xUnitSi, yLabel, yUnitSi, zLabel, zUnitSi]);

  const handlePointerDown = (event: PointerEvent<HTMLCanvasElement>): void => {
    dragRef.current = {
      active: true,
      startX: event.clientX,
      startY: event.clientY,
      startAz: camera.azimuthDeg,
      startEl: camera.elevationDeg,
    };
    event.currentTarget.setPointerCapture?.(event.pointerId);
  };

  const handlePointerMove = (event: PointerEvent<HTMLCanvasElement>): void => {
    if (!dragRef.current.active) return;
    const dx = event.clientX - dragRef.current.startX;
    const dy = event.clientY - dragRef.current.startY;
    setCamera((prev) => ({
      ...prev,
      azimuthDeg: dragRef.current.startAz + dx * 0.45,
      elevationDeg: Math.max(-85, Math.min(85, dragRef.current.startEl + dy * 0.35)),
    }));
  };

  const handlePointerUp = (): void => {
    dragRef.current.active = false;
  };

  return (
    <div
      className={cn(
        "flex flex-col gap-fm-1.5 rounded-fm-card border border-fm-border-subtle bg-fm-panel p-fm-2",
        className,
      )}
      data-slot="analytical-surface-3d-canvas"
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <span className="text-xs font-medium text-fm-primary">
          3D Surface · {grid.label} (Canvas2D, 0 WebGL)
        </span>
        <div className="flex items-center gap-fm-1.5">
          <div className="flex items-center gap-1 text-[11px] text-fm-secondary">
            <span>Wireframe</span>
            <Switch
              aria-label="Toggle 3D surface wireframe"
              checked={showMeshLines}
              onCheckedChange={setShowMeshLines}
            />
          </div>
          <Button
            aria-label="Zoom out 3D surface"
            onClick={() =>
              setCamera((c) => ({ ...c, zoom: Math.max(0.5, Number((c.zoom * 0.85).toFixed(2))) }))
            }
            size="icon"
            variant="ghost"
          >
            <ZoomOut size={13} aria-hidden="true" />
          </Button>
          <Button
            aria-label="Zoom in 3D surface"
            onClick={() =>
              setCamera((c) => ({ ...c, zoom: Math.min(2.5, Number((c.zoom * 1.15).toFixed(2))) }))
            }
            size="icon"
            variant="ghost"
          >
            <ZoomIn size={13} aria-hidden="true" />
          </Button>
          <Button
            aria-label="Reset 3D surface camera"
            onClick={() => setCamera(DEFAULT_CAMERA)}
            size="icon"
            variant="ghost"
          >
            <RotateCcw size={13} aria-hidden="true" />
          </Button>
        </div>
      </div>

      <div className="h-[320px] w-full overflow-hidden rounded-fm-input" ref={hostRef}>
        <canvas
          aria-label={`3D surface plot of ${zLabel} versus ${xLabel} and ${yLabel}`}
          className="h-full w-full cursor-grab active:cursor-grabbing"
          onPointerCancel={handlePointerUp}
          onPointerDown={handlePointerDown}
          onPointerMove={handlePointerMove}
          onPointerUp={handlePointerUp}
          ref={canvasRef}
          style={{ width: size.width, height: size.height }}
        />
      </div>
    </div>
  );
}

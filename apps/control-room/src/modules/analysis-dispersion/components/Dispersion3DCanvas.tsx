"use client";

import {
  useEffect,
  useMemo,
  useRef,
  useState,
  type JSX,
  type KeyboardEvent,
  type PointerEvent,
} from "react";
import { RotateCcw } from "lucide-react";

import { analysisContextStore } from "@/kernel/analysis";
import { resolveScientificChartPalette } from "@/shared/charts/ScientificEChart";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";
import { Slider } from "@/shared/ui/Slider";
import { Switch } from "@/shared/ui/Switch";
import {
  buildDispersion3DScene,
  formatScientificNumber,
  handleDispersionPointPick,
  projectNormalized3D,
  scientificSurfaceHsl,
  type DispersionUiRegime,
  type ResolvedDispersionBundle,
} from "../dispersionModel";
import { dispersionModuleStore, useDispersionSelector } from "../dispersionStore";

export interface Dispersion3DCanvasProps {
  readonly bundle: ResolvedDispersionBundle;
}

const REGIME_OPTIONS: readonly { label: string; value: DispersionUiRegime }[] = [
  { label: "Dipolar DE/BV", value: "dipolar_de_bv" },
  { label: "Exchange", value: "exchange_wide" },
  { label: "OOP FVMSW", value: "oop_fvmsw" },
];

/**
 * Rotatable Z-sorted Canvas2D 3D dispersion surface f(k_z, k_y):
 * - 0 WebGL contexts, flat Canvas2D rendering using resolved theme tokens only
 * - Projected base IFCs, dashed ROI box, draggable f_0 slicing plane
 * - 3 regimes (Dipolar DE/BV | Exchange Wide | OOP FVMSW), PSSW n=1 subband toggle
 * - 3D slab & H_0 field gizmo inset
 * - Decision 2B explicit ANALYTIC MODEL badge & toggle + Review Focus #4 click handling
 */
export function Dispersion3DCanvas({ bundle }: Dispersion3DCanvasProps): JSX.Element {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const hostRef = useRef<HTMLDivElement | null>(null);
  const [size, setSize] = useState<{ w: number; h: number }>({ w: 520, h: 320 });
  const dragRef = useRef<{
    active: boolean;
    moved: boolean;
    startX: number;
    startY: number;
    startAz: number;
    startEl: number;
  }>({
    active: false,
    moved: false,
    startX: 0,
    startY: 0,
    startAz: -38,
    startEl: 28,
  });

  const uiRegime = useDispersionSelector((s) => s.uiRegime);
  const showPssw = useDispersionSelector((s) => s.showPssw);
  const showBaseIfcs = useDispersionSelector((s) => s.showBaseIfcs);
  const azimuthDeg = useDispersionSelector((s) => s.azimuthDeg);
  const elevationDeg = useDispersionSelector((s) => s.elevationDeg);
  const zoom = useDispersionSelector((s) => s.zoom);
  const selectedPoint = useDispersionSelector((s) => s.selectedPoint);
  const thetaHDeg = useDispersionSelector((s) => s.material.theta_H_deg);

  const f0GHz = bundle.defaultF0GHz;

  useEffect(() => {
    const host = hostRef.current;
    if (!host || typeof ResizeObserver !== "function") return;
    const observer = new ResizeObserver((entries) => {
      const rect = entries[0]?.contentRect;
      if (!rect) return;
      const w = Math.max(240, Math.round(rect.width));
      const h = Math.max(220, Math.round(rect.height));
      setSize((prev) => (prev.w === w && prev.h === h ? prev : { w, h }));
    });
    observer.observe(host);
    return () => observer.disconnect();
  }, []);

  const scene = useMemo(
    () =>
      buildDispersion3DScene(
        bundle,
        size.w,
        size.h,
        { azimuthDeg, elevationDeg, zoom },
        { showPssw, showBaseIfcs, f0GHz, selectedPoint },
      ),
    [azimuthDeg, bundle, elevationDeg, f0GHz, selectedPoint, showBaseIfcs, showPssw, size.h, size.w, zoom],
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

    const palette = resolveScientificChartPalette(canvas);
    const accentMauve = palette.series[4] ?? palette.accent;
    const tealTone = palette.series[1] ?? palette.live;
    const peachTone = palette.series[3] ?? palette.warning;

    // Flat Catppuccin panel background (zero glow/shadow)
    ctx.fillStyle = palette.panelBackground;
    ctx.fillRect(0, 0, size.w, size.h);

    if (!bundle.analyticVisible && bundle.isAnalyticModel) {
      ctx.fillStyle = palette.textMuted;
      ctx.font = `12px ${palette.fontFamily}`;
      ctx.textAlign = "center";
      ctx.fillText(
        "ANALYTIC MODEL overlay hidden — toggle visibility or load a 2D dispersion dataset",
        size.w * 0.5,
        size.h * 0.5,
      );
      return;
    }

    // 1. Base plane box & projected base IFCs
    ctx.save();
    ctx.strokeStyle = palette.borderSubtle;
    ctx.lineWidth = 1;
    ctx.beginPath();
    ctx.moveTo(scene.axes.origin.x, scene.axes.origin.y);
    ctx.lineTo(scene.axes.kzEnd.x, scene.axes.kzEnd.y);
    ctx.moveTo(scene.axes.origin.x, scene.axes.origin.y);
    ctx.lineTo(scene.axes.kyEnd.x, scene.axes.kyEnd.y);
    ctx.moveTo(scene.axes.origin.x, scene.axes.origin.y);
    ctx.lineTo(scene.axes.fEnd.x, scene.axes.fEnd.y);
    ctx.stroke();

    if (showBaseIfcs) {
      for (const seg of scene.baseIfcSegments) {
        ctx.beginPath();
        ctx.strokeStyle = seg.isActiveF0 ? accentMauve : palette.borderControl;
        ctx.globalAlpha = seg.isActiveF0 ? 0.92 : 0.42;
        ctx.lineWidth = seg.isActiveF0 ? 1.8 : 0.9;
        ctx.moveTo(seg.a.x, seg.a.y);
        ctx.lineTo(seg.b.x, seg.b.y);
        ctx.stroke();
      }
      ctx.globalAlpha = 1;
    }

    // 2. Dashed ROI box on base plane
    if (scene.roiBoxCorners.length === 4) {
      ctx.setLineDash([4, 3]);
      ctx.strokeStyle = tealTone;
      ctx.lineWidth = 1.25;
      ctx.beginPath();
      ctx.moveTo(scene.roiBoxCorners[0]!.x, scene.roiBoxCorners[0]!.y);
      for (let i = 1; i < 4; i++) {
        ctx.lineTo(scene.roiBoxCorners[i]!.x, scene.roiBoxCorners[i]!.y);
      }
      ctx.closePath();
      ctx.stroke();
      ctx.setLineDash([]);
    }

    // 3. Back-to-front Z-sorted surface quads (fundamental + optional PSSW n=1)
    for (const quad of scene.quads) {
      const [p0, p1, p2, p3] = quad.pts;
      ctx.beginPath();
      ctx.moveTo(p0.x, p0.y);
      ctx.lineTo(p1.x, p1.y);
      ctx.lineTo(p2.x, p2.y);
      ctx.lineTo(p3.x, p3.y);
      ctx.closePath();
      ctx.fillStyle = scientificSurfaceHsl(
        quad.normFreq,
        quad.isPssw ? 0.36 : 0.86,
        palette.theme,
      );
      ctx.fill();
      ctx.strokeStyle = palette.borderSubtle;
      ctx.globalAlpha = quad.isPssw ? 0.25 : 0.22;
      ctx.lineWidth = 0.5;
      ctx.stroke();
      ctx.globalAlpha = 1;
    }

    // 4. Draggable f_0 horizontal slicing plane + highlighted iso-frequency contour on surface
    if (scene.f0PlaneCorners.length === 4) {
      ctx.beginPath();
      ctx.moveTo(scene.f0PlaneCorners[0]!.x, scene.f0PlaneCorners[0]!.y);
      for (let i = 1; i < 4; i++) {
        ctx.lineTo(scene.f0PlaneCorners[i]!.x, scene.f0PlaneCorners[i]!.y);
      }
      ctx.closePath();
      ctx.fillStyle = accentMauve;
      ctx.globalAlpha = 0.1;
      ctx.fill();
      ctx.globalAlpha = 0.65;
      ctx.strokeStyle = accentMauve;
      ctx.setLineDash([5, 3]);
      ctx.lineWidth = 1.1;
      ctx.stroke();
      ctx.setLineDash([]);
      ctx.globalAlpha = 1;
    }

    ctx.strokeStyle = accentMauve;
    ctx.lineWidth = 2.0;
    for (const seg of scene.f0SurfaceContour) {
      ctx.beginPath();
      ctx.moveTo(seg.a.x, seg.a.y);
      ctx.lineTo(seg.b.x, seg.b.y);
      ctx.stroke();
    }

    // 5. Projected 1D simulated dispersion points onto surface
    if (scene.overlaid1DPoints.length > 0) {
      ctx.fillStyle = peachTone;
      ctx.strokeStyle = palette.background;
      ctx.lineWidth = 1;
      for (const item of scene.overlaid1DPoints) {
        ctx.beginPath();
        ctx.arc(item.pt.x, item.pt.y, 3.2, 0, Math.PI * 2);
        ctx.fill();
        ctx.stroke();
      }
    }

    // 6. Selected k* marker
    if (scene.selectedMarker) {
      ctx.beginPath();
      ctx.arc(scene.selectedMarker.x, scene.selectedMarker.y, 5.2, 0, Math.PI * 2);
      ctx.fillStyle = palette.warning;
      ctx.fill();
      ctx.strokeStyle = palette.background;
      ctx.lineWidth = 1.6;
      ctx.stroke();
    }

    // 7. Axis labels (STIX Two Text italic symbols)
    ctx.fillStyle = palette.textSecondary;
    ctx.font = `italic 12px ${palette.symbolFontFamily}`;
    ctx.textAlign = "left";
    ctx.fillText("k_z (BV)", scene.axes.kzEnd.x + 4, scene.axes.kzEnd.y + 4);
    ctx.fillText("k_y (DE)", scene.axes.kyEnd.x + 4, scene.axes.kyEnd.y + 4);
    ctx.fillText("f (GHz)", scene.axes.fEnd.x - 10, scene.axes.fEnd.y - 6);

    // 8. 3D Slab & H_0 Field Gizmo Inset (top-right corner, pure Canvas2D)
    const gizmoSize = 68;
    const gx = size.w - gizmoSize - 10;
    const gy = 10;
    ctx.fillStyle = palette.background;
    ctx.globalAlpha = 0.85;
    ctx.fillRect(gx, gy, gizmoSize, gizmoSize);
    ctx.globalAlpha = 1;
    ctx.strokeStyle = palette.borderControl;
    ctx.lineWidth = 1;
    ctx.strokeRect(gx, gy, gizmoSize, gizmoSize);

    const gizmoCam = { azimuthDeg, elevationDeg, zoom: 0.92 };
    const gp = (x: number, y: number, z: number) => {
      const p = projectNormalized3D(x, y, z, gizmoSize, gizmoSize, gizmoCam);
      return { x: gx + p.x, y: gy + p.y };
    };
    // Thin ferromagnetic slab outline
    const slabTop = [
      gp(-0.85, -0.55, 0.12),
      gp(0.85, -0.55, 0.12),
      gp(0.85, 0.55, 0.12),
      gp(-0.85, 0.55, 0.12),
    ];
    ctx.beginPath();
    ctx.moveTo(slabTop[0]!.x, slabTop[0]!.y);
    for (let i = 1; i < 4; i++) ctx.lineTo(slabTop[i]!.x, slabTop[i]!.y);
    ctx.closePath();
    ctx.fillStyle = palette.accent;
    ctx.globalAlpha = 0.24;
    ctx.fill();
    ctx.globalAlpha = 0.85;
    ctx.strokeStyle = palette.accent;
    ctx.lineWidth = 1;
    ctx.stroke();
    ctx.globalAlpha = 1;

    // H_0 bias field vector (tilted by theta_H_deg)
    const thetaRad = (thetaHDeg * Math.PI) / 180;
    const hStart = gp(0, 0, 0.12);
    const hEnd = gp(0.9 * Math.cos(thetaRad), 0, 0.12 + 0.9 * Math.sin(thetaRad));
    ctx.beginPath();
    ctx.strokeStyle = palette.danger;
    ctx.lineWidth = 1.8;
    ctx.moveTo(hStart.x, hStart.y);
    ctx.lineTo(hEnd.x, hEnd.y);
    ctx.stroke();
    ctx.fillStyle = palette.danger;
    ctx.font = `italic 10px ${palette.symbolFontFamily}`;
    ctx.fillText("H₀", hEnd.x + 2, hEnd.y - 2);
    ctx.restore();
  }, [azimuthDeg, bundle, elevationDeg, scene, showBaseIfcs, size.h, size.w, thetaHDeg]);

  const onPointerDown = (event: PointerEvent<HTMLCanvasElement>) => {
    event.currentTarget.setPointerCapture(event.pointerId);
    dragRef.current = {
      active: true,
      moved: false,
      startX: event.clientX,
      startY: event.clientY,
      startAz: azimuthDeg,
      startEl: elevationDeg,
    };
  };

  const onPointerMove = (event: PointerEvent<HTMLCanvasElement>) => {
    if (!dragRef.current.active) return;
    const dx = event.clientX - dragRef.current.startX;
    const dy = event.clientY - dragRef.current.startY;
    if (Math.hypot(dx, dy) > 4) {
      dragRef.current.moved = true;
    }
    if (dragRef.current.moved) {
      dispersionModuleStore.patchState({
        azimuthDeg: dragRef.current.startAz + dx * 0.45,
        elevationDeg: Math.max(8, Math.min(82, dragRef.current.startEl + dy * 0.35)),
      });
    }
  };

  const onPointerUp = (event: PointerEvent<HTMLCanvasElement>) => {
    const wasMoved = dragRef.current.moved;
    dragRef.current.active = false;
    if (wasMoved) return;

    // Pick closest projected surface quad to pointer coordinates
    const rect = event.currentTarget.getBoundingClientRect();
    const px = event.clientX - rect.left;
    const py = event.clientY - rect.top;

    let bestDistSq = Number.POSITIVE_INFINITY;
    let bestKz = 0;
    let bestKy = 0;
    for (const quad of scene.quads) {
      if (quad.isPssw) continue;
      const cx =
        0.25 * (quad.pts[0].x + quad.pts[1].x + quad.pts[2].x + quad.pts[3].x);
      const cy =
        0.25 * (quad.pts[0].y + quad.pts[1].y + quad.pts[2].y + quad.pts[3].y);
      const dSq = (cx - px) * (cx - px) + (cy - py) * (cy - py);
      if (dSq < bestDistSq) {
        bestDistSq = dSq;
        bestKz = quad.kzCenter;
        bestKy = quad.kyCenter;
      }
    }

    const picked = handleDispersionPointPick(bestKz, bestKy, bundle, analysisContextStore);
    dispersionModuleStore.setSelectedPoint(picked.selectedPoint);
  };

  const fRangeMin = bundle.fMinGHz;
  const fRangeMax = Math.max(bundle.fMinGHz + 0.1, bundle.fMaxGHz);

  return (
    <section
      className="fm-analysis-plots__panel"
      aria-label="3D Dispersion Surface f(k_z, k_y)"
      style={{ display: "flex", flexDirection: "column", minInlineSize: 0 }}
    >
      <header className="fm-analysis-plots__header">
        <div style={{ display: "flex", alignItems: "center", gap: "var(--fm-space-2)", minInlineSize: 0 }}>
          <h3>
            3D Dispersion{" "}
            <span style={{ fontFamily: "var(--fm-font-symbol)", fontStyle: "italic" }}>
              f(k_z, k_y)
            </span>
          </h3>
          <Badge variant={bundle.isAnalyticModel ? "warning" : "accent"}>
            {bundle.provenanceBadge}
          </Badge>
        </div>
        <div style={{ display: "flex", alignItems: "center", gap: "var(--fm-space-2)", flexWrap: "wrap" }}>
          <SegmentedControl
            aria-label="Dispersion physical regime"
            options={REGIME_OPTIONS}
            value={uiRegime}
            onValueChange={(next) => dispersionModuleStore.setUiRegime(next)}
          />
          <label style={{ display: "inline-flex", alignItems: "center", gap: "var(--fm-space-1)", fontSize: "var(--fm-font-size-xs)" }}>
            <Switch
              checked={showPssw}
              onCheckedChange={(checked) => dispersionModuleStore.patchState({ showPssw: checked })}
              aria-label={`Toggle ${bundle.secondaryBranchLabel} surface`}
            />
            <span style={{ whiteSpace: "nowrap" }}>{bundle.secondaryBranchLabel}</span>
          </label>
          <Button
            size="sm"
            variant="ghost"
            onClick={() =>
              dispersionModuleStore.patchState({ azimuthDeg: -38, elevationDeg: 28, zoom: 1.0 })
            }
            aria-label="Reset 3D view"
          >
            <RotateCcw size={13} aria-hidden="true" />
          </Button>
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
          aria-roledescription="interactive 3D dispersion surface"
          style={{ width: "100%", height: "100%", display: "block", cursor: "grab" }}
          onPointerDown={onPointerDown}
          onPointerMove={onPointerMove}
          onPointerUp={onPointerUp}
          onKeyDown={(event: KeyboardEvent<HTMLCanvasElement>) => {
            const state = dispersionModuleStore.get();
            const stepAz = event.shiftKey ? 20 : 8;
            const stepEl = event.shiftKey ? 12 : 6;
            if (event.key === "ArrowLeft") {
              event.preventDefault();
              dispersionModuleStore.patchState({ azimuthDeg: state.azimuthDeg - stepAz });
            } else if (event.key === "ArrowRight") {
              event.preventDefault();
              dispersionModuleStore.patchState({ azimuthDeg: state.azimuthDeg + stepAz });
            } else if (event.key === "ArrowUp") {
              event.preventDefault();
              dispersionModuleStore.patchState({
                elevationDeg: Math.min(85, state.elevationDeg + stepEl),
              });
            } else if (event.key === "ArrowDown") {
              event.preventDefault();
              dispersionModuleStore.patchState({
                elevationDeg: Math.max(5, state.elevationDeg - stepEl),
              });
            } else if (event.key === "+" || event.key === "=") {
              event.preventDefault();
              dispersionModuleStore.patchState({
                zoom: Math.min(2.5, state.zoom * 1.12),
              });
            } else if (event.key === "-" || event.key === "_") {
              event.preventDefault();
              dispersionModuleStore.patchState({
                zoom: Math.max(0.5, state.zoom / 1.12),
              });
            } else if (event.key === "Home" || event.key === "0") {
              event.preventDefault();
              dispersionModuleStore.patchState({ azimuthDeg: -38, elevationDeg: 28, zoom: 1.0 });
            } else if (event.key === "Enter" || event.key === " ") {
              event.preventDefault();
              const picked = handleDispersionPointPick(0, 0, bundle, analysisContextStore);
              dispersionModuleStore.setSelectedPoint(picked.selectedPoint);
            } else if (event.key === "Escape") {
              event.preventDefault();
              dispersionModuleStore.setSelectedPoint(null);
            }
          }}
          aria-label="Interactive 3D dispersion surface canvas (use Arrow keys to orbit, +/- to zoom, Enter to pick k=0, Home to reset)"
        />
      </div>

      <footer
        className="fm-analysis-plots__physical-context"
        style={{
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          gap: "var(--fm-space-3)",
          flexWrap: "wrap",
          fontVariantNumeric: "tabular-nums",
        }}
      >
        <div style={{ display: "flex", alignItems: "center", gap: "var(--fm-space-2)", flex: "1 1 220px", minInlineSize: 0 }}>
          <span
            style={{
              fontFamily: "var(--fm-font-symbol)",
              fontStyle: "italic",
              whiteSpace: "nowrap",
              flexShrink: 0,
            }}
          >
            f₀
          </span>
          <Slider
            aria-label="Iso-frequency plane f0"
            min={fRangeMin}
            max={fRangeMax}
            step={Math.max(0.02, (fRangeMax - fRangeMin) / 160)}
            value={[f0GHz]}
            onValueChange={(vals) => {
              const v = vals[0];
              if (v !== undefined) {
                dispersionModuleStore.patchState({ f0GHz: v });
                analysisContextStore.patchFocus({ frequencyHz: v * 1e9 });
              }
            }}
            valueText={(v) => formatScientificNumber(v, 2, "GHz")}
          />
          <span style={{ whiteSpace: "nowrap", flexShrink: 0 }}>
            {formatScientificNumber(f0GHz, 2, "GHz")}
          </span>
        </div>

        <div style={{ display: "flex", alignItems: "center", gap: "var(--fm-space-3)" }}>
          <span>
            <em style={{ fontFamily: "var(--fm-font-symbol)" }}>f</em>(0) ={" "}
            {formatScientificNumber(bundle.fKittelGHz, 2, "GHz")}
          </span>
          {selectedPoint && (
            <span>
              <em style={{ fontFamily: "var(--fm-font-symbol)" }}>k</em>* = (
              {formatScientificNumber(selectedPoint.kzRadPerUm, 2)},{" "}
              {formatScientificNumber(selectedPoint.kyRadPerUm, 2)}) rad/μm · |
              <em style={{ fontFamily: "var(--fm-font-symbol)" }}>v</em>_g| ={" "}
              {formatScientificNumber(selectedPoint.grad.vgMagKmPerS, 2, "km/s")}
            </span>
          )}
        </div>
      </footer>
    </section>
  );
}

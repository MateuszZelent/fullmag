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
import { Box, Camera, Download, RotateCcw } from "lucide-react";

import { useAnalysisContextSelector, useAnalysisContextStore } from "@/kernel/analysis";
import { resolveScientificChartPalette } from "@/shared/charts/ScientificEChart";
import { useThemeRevision } from "@/shared/charts/useThemeRevision";
import {
  Plot3DExportDialog,
  type Plot3DExportDialogModel3DConfig,
  type Plot3DExportDialogPngConfig,
} from "@/shared/export-3d/Plot3DExportDialog";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuTrigger,
} from "@/shared/ui/ContextMenu";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuTrigger,
} from "@/shared/ui/DropdownMenu";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";
import { Slider } from "@/shared/ui/Slider";
import { Switch } from "@/shared/ui/Switch";
import {
  defaultDispersionCoordinateMode,
  exportDispersion3DModelFile,
  exportDispersion3DPngFile,
  renderDispersion3DToContext,
  summarizeDispersion3DMesh,
  type Dispersion3DCoordinateMode,
} from "../dispersionExport";
import {
  buildDispersion3DScene,
  projectDispersion3DSimulatedPoint,
  formatScientificNumber,
  handleDispersionPointPick,
  type DispersionUiRegime,
  type ResolvedDispersionBundle,
} from "../dispersionModel";
import { dispersionModuleStore, useDispersionSelector } from "../dispersionStore";

export interface Dispersion3DCanvasProps {
  readonly bundle: ResolvedDispersionBundle;
  readonly analyticBadgeLabel?: string | null;
}

const REGIME_OPTIONS: readonly { label: string; value: DispersionUiRegime }[] = [
  { label: "Dipolar DE/BV", value: "dipolar_de_bv" },
  { label: "Exchange", value: "exchange_wide" },
  { label: "OOP FVMSW", value: "oop_fvmsw" },
];

const DISPERSION_3D_COORD_OPTIONS: readonly { readonly value: Dispersion3DCoordinateMode; readonly label: string }[] = [
  { value: "normalized", label: "Display proportions (normalized plot box)" },
  { value: "physical", label: "Physical units (k_z, k_y in rad/µm · f in GHz)" },
];

/**
 * Rotatable Z-sorted Canvas2D 3D dispersion surface f(k_z, k_y):
 * - 0 WebGL contexts, flat Canvas2D rendering using resolved theme tokens only
 * - Projected base IFCs, dashed ROI box, draggable f_0 slicing plane
 * - 3 regimes (Dipolar DE/BV | Exchange Wide | OOP FVMSW), PSSW n=1 subband toggle
 * - 3D slab & H_0 field gizmo inset
 * - Dual-mode export: 2D PNG (1×/2×/4×, viewport/transparent) & 3D model (GLB/glTF/VTU/VTU.zip)
 */
export function Dispersion3DCanvas({
  bundle,
  analyticBadgeLabel,
}: Dispersion3DCanvasProps): JSX.Element {
  const analysisContext = useAnalysisContextStore();
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const hostRef = useRef<HTMLDivElement | null>(null);
  const themeRevision = useThemeRevision();
  const [size, setSize] = useState<{ w: number; h: number }>({ w: 520, h: 320 });
  const [showHud, setShowHud] = useState(true);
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
  const analyticOverlayEnabled = useAnalysisContextSelector((s) => s.analyticOverlayEnabled);
  const showSimulationPoints = useDispersionSelector((s) => s.showSimulationPoints3D);
  const fitSimulationPoints = useDispersionSelector((s) => s.fitSimulationPoints3D);
  const showPssw = useDispersionSelector((s) => s.showPssw);
  const showBaseIfcs = useDispersionSelector((s) => s.showBaseIfcs);
  const azimuthDeg = useDispersionSelector((s) => s.azimuthDeg);
  const elevationDeg = useDispersionSelector((s) => s.elevationDeg);
  const zoom = useDispersionSelector((s) => s.zoom);
  const selectedPoint = useDispersionSelector((s) => s.selectedPoint);
  const material = useDispersionSelector((s) => s.material);
  const thetaHDeg = material.theta_H_deg;
  const exportDialog = useDispersionSelector((s) => s.exportDialog);

  const f0GHz = bundle.defaultF0GHz;
  const exportDialogOpen = exportDialog?.target === "3d";
  const exportDialogMode = exportDialog?.target === "3d" ? exportDialog.mode : "png";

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

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const handleWheel = (event: WheelEvent) => {
      if (!event.altKey) return;
      event.preventDefault();
      const curZoom = dispersionModuleStore.get().zoom;
      const factor = event.deltaY > 0 ? 0.9 : 1 / 0.9;
      const nextZoom = Math.max(0.55, Math.min(2.6, Number((curZoom * factor).toFixed(3))));
      dispersionModuleStore.patchState({ zoom: nextZoom });
    };
    canvas.addEventListener("wheel", handleWheel, { passive: false });
    return () => canvas.removeEventListener("wheel", handleWheel);
  }, []);

  const camera = useMemo(
    () => ({ azimuthDeg, elevationDeg, zoom }),
    [azimuthDeg, elevationDeg, zoom],
  );

  const scene = useMemo(
    () =>
      buildDispersion3DScene(
        bundle,
        size.w,
        size.h,
        camera,
        {
          showPssw, showBaseIfcs, f0GHz, selectedPoint,
          showSimulatedPoints: showSimulationPoints,
          fitSimulatedPoints: fitSimulationPoints,
        },
      ),
    [bundle, camera, f0GHz, fitSimulationPoints, selectedPoint, showBaseIfcs, showPssw, showSimulationPoints, size.h, size.w],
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
    renderDispersion3DToContext(ctx, bundle, scene, size.w, size.h, palette, {
      background: "view",
      showBaseIfcs,
      includeAnnotations: showHud,
      includeGizmo: showHud,
      includeColorbar: showHud,
      camera,
      thetaHDeg,
    });
  }, [bundle, camera, scene, showBaseIfcs, showHud, size.h, size.w, themeRevision, thetaHDeg]);

  const meshSummary = useMemo(
    () =>
      summarizeDispersion3DMesh(bundle, {
        includeSecondaryBranch: showPssw,
        includeF0Plane: true,
        material,
        displayDomain: scene.domain,
        pointCount: scene.overlaid1DPoints.length,
      }),
    [bundle, material, scene.domain, scene.overlaid1DPoints.length, showPssw],
  );

  const pngExportConfig = useMemo<Plot3DExportDialogPngConfig>(
    () => ({
      annotationsLabel: "Include axes, f₀ plane & frequency colorbar",
      orientationGizmoLabel: "Include H₀ slab gizmo",
      onExportPng: async (pngOptions) => {
        await exportDispersion3DPngFile({
          bundle,
          cssWidth: size.w,
          cssHeight: size.h,
          camera,
          showPssw,
          showBaseIfcs,
          f0GHz,
          selectedPoint,
          showSimulatedPoints: showSimulationPoints,
          fitSimulatedPoints: fitSimulationPoints,
          thetaHDeg,
          themeAnchor: canvasRef.current,
          pngOptions,
        });
      },
    }),
    [bundle, camera, f0GHz, fitSimulationPoints, selectedPoint, showBaseIfcs, showPssw, showSimulationPoints, size.h, size.w, thetaHDeg],
  );

  const model3DExportConfig = useMemo<Plot3DExportDialogModel3DConfig>(
    () => ({
      summaryBadges: [
        { label: bundle.provenanceBadge, accent: !bundle.isAnalyticModel },
        { label: bundle.modelMeta.name },
        { label: "frequency_ghz [GHz]" },
      ],
      summaryMeta: meshSummary.summaryMeta,
      coordinateModeOptions: DISPERSION_3D_COORD_OPTIONS,
      defaultCoordinateMode: defaultDispersionCoordinateMode,
      toggles: [
        {
          id: "axesAndHud",
          label: "Include 3D axes, ticks, grid & colorbar (PPTX)",
          defaultChecked: true,
          hideForFormats: ["vtu", "vtu_zip"],
          description:
            "Embed solid 3D k_z / k_y / f axes, numeric tick labels, frequency colorbar, and figure header directly into GLB/glTF for PowerPoint & Blender.",
        },
        {
          id: "darkLabels",
          label: "Dark-slide label cards (for dark PPTX backgrounds)",
          defaultChecked: false,
          hideForFormats: ["vtu", "vtu_zip"],
          description:
            "Use light ink on dark cards instead of publication dark-on-white cards.",
        },
        {
          id: "secondaryBranch",
          label: `Include ${bundle.secondaryBranchLabel} surface`,
          defaultChecked: showPssw && meshSummary.hasSecondaryBranch,
          disabled: !meshSummary.hasSecondaryBranch,
          description: meshSummary.hasSecondaryBranch
            ? `Export the secondary ${bundle.secondaryBranchLabel} dispersion branch alongside the primary surface.`
            : "Secondary branch is unavailable for the active dispersion model.",
        },
        {
          id: "f0Plane",
          label: `Include f₀ slicing plane (${formatScientificNumber(f0GHz, 2, "GHz")})`,
          disabled: !scene.domain.showSurface,
          defaultChecked: scene.domain.showSurface,
          description: "Add a translucent horizontal reference plane at the active iso-frequency f₀.",
        },
        ...(bundle.simulated1DPoints.length > 0
          ? [
              {
                id: "simulatedPoints",
                label: "Include simulated 1D ridge markers",
                defaultChecked: showSimulationPoints,
                description: "Embed the projected simulation points as markers.",
              },
            ]
          : []),
        {
          id: "wireframe",
          label: "Include surface mesh wireframe",
          defaultChecked: false,
          description: "Overlay mesh edges on the exported 3D surface.",
        },
      ],
      onExport3D: async (req) => {
        await exportDispersion3DModelFile(bundle, {
          format: req.format,
          filename: req.filename,
          coordinateMode:
            req.coordinateMode === "physical" ? "physical" : "normalized",
          includeSecondaryBranch: Boolean(req.toggles.secondaryBranch),
          includeF0Plane: Boolean(req.toggles.f0Plane),
          includeWireframe: Boolean(req.toggles.wireframe),
          includeSimulatedPoints: Boolean(req.toggles.simulatedPoints),
          fitSimulatedPoints: fitSimulationPoints,
          includeAxesAndHud: req.toggles.axesAndHud !== false,
          labelTheme: req.toggles.darkLabels ? "dark" : "light",
          f0GHz,
          material,
          signal: req.signal,
        });
      },
    }),
    [bundle, f0GHz, fitSimulationPoints, material, meshSummary, scene.domain.showSurface, showPssw, showSimulationPoints],
  );

  const onPointerDown = (event: PointerEvent<HTMLCanvasElement>) => {
    if (event.button !== 0) return;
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
        elevationDeg: Math.max(-85, Math.min(85, dragRef.current.startEl + dy * 0.35)),
      });
    }
  };

  const onPointerCancel = (event: PointerEvent<HTMLCanvasElement>) => {
    dragRef.current.active = false;
    dragRef.current.moved = false;
    if (event.currentTarget.hasPointerCapture?.(event.pointerId)) {
      event.currentTarget.releasePointerCapture(event.pointerId);
    }
  };

  const onPointerUp = (event: PointerEvent<HTMLCanvasElement>) => {
    if (!dragRef.current.active) return;
    const wasMoved = dragRef.current.moved;
    dragRef.current.active = false;
    if (event.currentTarget.hasPointerCapture?.(event.pointerId)) {
      event.currentTarget.releasePointerCapture(event.pointerId);
    }
    if (wasMoved) return;

    const rect = event.currentTarget.getBoundingClientRect();
    const px = rect.width > 0 ? ((event.clientX - rect.left) / rect.width) * size.w : 0;
    const py = rect.height > 0 ? ((event.clientY - rect.top) / rect.height) * size.h : 0;

    let closestPoint: (typeof scene.overlaid1DPoints)[number] | undefined;
    let closestPointDistSq = 9 ** 2;
    for (const point of scene.overlaid1DPoints) {
      const distanceSq = (point.pt.x - px) ** 2 + (point.pt.y - py) ** 2;
      if (distanceSq < closestPointDistSq) {
        closestPoint = point;
        closestPointDistSq = distanceSq;
      }
    }
    if (closestPoint) {
      const sample = closestPoint.source;
      const [kz, ky] = projectDispersion3DSimulatedPoint(sample, scene.domain);
      const picked = handleDispersionPointPick(kz, ky, bundle, analysisContext, {
        frequencyGHz: sample.freqGHz,
        fromSimulation: true,
        physicalKInPlaneRadPerM: sample.kxRadPerUm !== undefined
          ? [sample.kxRadPerUm * 1e6, sample.kyRadPerUm * 1e6]
          : undefined,
      });
      dispersionModuleStore.setSelectedPoint(picked.selectedPoint);
      return;
    }

    // Test the front-most rendered quad first, including the secondary branch.
    const quad = scene.quads.findLast(({ pts }) => {
      let positive = false;
      let negative = false;
      for (let i = 0; i < pts.length; i++) {
        const a = pts[i]!;
        const b = pts[(i + 1) % pts.length]!;
        const cross = (b.x - a.x) * (py - a.y) - (b.y - a.y) * (px - a.x);
        positive ||= cross > 0;
        negative ||= cross < 0;
        if (positive && negative) return false;
      }
      return positive || negative;
    });
    if (!quad) return;
    const picked = handleDispersionPointPick(
      quad.kzCenter, quad.kyCenter, bundle, analysisContext,
      { frequencyGHz: quad.freqCenterGHz, fromSimulation: bundle.hasSimulated2DGrid },
    );
    dispersionModuleStore.setSelectedPoint(picked.selectedPoint);
  };

  const fRangeMin = bundle.fMinGHz;
  const fRangeMax = Math.max(bundle.fMinGHz + 0.1, bundle.fMaxGHz);
  const kAxisLabelPair = `${scene.domain.firstAxis}, k_y`;

  return (
    <section
      className="fm-analysis-plots__panel"
      aria-label={`3D Dispersion Surface f(${kAxisLabelPair})`}
      style={{ display: "flex", flexDirection: "column", minInlineSize: 0 }}
    >
      <header className="fm-analysis-plots__header">
        <div style={{ display: "flex", alignItems: "center", gap: "var(--fm-space-2)", minInlineSize: 0 }}>
          <h3>
            3D Dispersion{" "}
            <span style={{ fontFamily: "var(--fm-font-symbol)", fontStyle: "italic" }}>
              f({kAxisLabelPair})
            </span>
          </h3>
          <Badge variant={bundle.isAnalyticModel ? "warning" : "accent"}>
            {bundle.isAnalyticModel && analyticBadgeLabel
              ? analyticBadgeLabel
              : bundle.provenanceBadge}
          </Badge>
        </div>
        <div style={{ display: "flex", alignItems: "center", gap: "var(--fm-space-2)", flexWrap: "wrap" }}>
          <SegmentedControl
            aria-label="Dispersion physical regime"
            options={REGIME_OPTIONS}
            value={uiRegime}
            onValueChange={(next) => dispersionModuleStore.setUiRegime(next)}
          />
          {bundle.isAnalyticModel && (
            <Button
              type="button"
              size="sm"
              variant={analyticOverlayEnabled ? "secondary" : "ghost"}
              aria-pressed={analyticOverlayEnabled}
              onClick={() => analysisContext.setAnalyticOverlayEnabled(!analyticOverlayEnabled)}
            >
              Analytical model
            </Button>
          )}
          {bundle.simulated1DPoints.length > 0 && (
            <Button
              type="button"
              size="sm"
              variant={showSimulationPoints ? "secondary" : "ghost"}
              aria-pressed={showSimulationPoints}
              onClick={() => dispersionModuleStore.patchState({ showSimulationPoints3D: !showSimulationPoints })}
            >
              Simulation points
            </Button>
          )}
          {showSimulationPoints && bundle.simulated1DPoints.length > 0 && scene.domain.showSurface && (
            <Button
              type="button"
              size="sm"
              variant={fitSimulationPoints ? "secondary" : "ghost"}
              aria-pressed={fitSimulationPoints}
              onClick={() => dispersionModuleStore.patchState({ fitSimulationPoints3D: !fitSimulationPoints })}
            >
              Fit points
            </Button>
          )}
          {scene.domain.showSurface && !bundle.hasSimulated2DGrid && (
          <label style={{ display: "inline-flex", alignItems: "center", gap: "var(--fm-space-1)", fontSize: "var(--fm-font-size-xs)" }}>
            <Switch
              checked={showPssw}
              onCheckedChange={(checked) => dispersionModuleStore.patchState({ showPssw: checked })}
              aria-label={`Toggle ${bundle.secondaryBranchLabel} surface`}
            />
            <span style={{ whiteSpace: "nowrap" }}>{bundle.secondaryBranchLabel}</span>
          </label>
          )}
          <Button
            type="button"
            size="sm"
            variant={showHud ? "secondary" : "ghost"}
            aria-pressed={showHud}
            aria-label="Toggle 3D axes, ticks, triad and colorbar HUD"
            title="Toggle 3D axes, grid cage, orientation triad & frequency colorbar"
            onClick={() => setShowHud((prev) => !prev)}
            style={{ minBlockSize: 26 }}
          >
            Axes HUD
          </Button>
          <DropdownMenu>
            <DropdownMenuTrigger asChild>
              <Button
                aria-label="Export 3D dispersion plot"
                size="sm"
                title="Export PNG or 3D model (GLB, glTF, VTK)"
                variant="ghost"
              >
                <Download aria-hidden="true" size={13} />
                <span>Export</span>
              </Button>
            </DropdownMenuTrigger>
            <DropdownMenuContent align="end">
              <DropdownMenuLabel>Export 3D plot</DropdownMenuLabel>
              <DropdownMenuItem
                onSelect={() => dispersionModuleStore.openExportDialog("3d", "png")}
              >
                <Camera aria-hidden="true" size={13} />
                Export PNG (2D)…
              </DropdownMenuItem>
              <DropdownMenuItem
                disabled={!scene.domain.showSurface && bundle.simulated1DPoints.length === 0}
                onSelect={() => dispersionModuleStore.openExportDialog("3d", "3d")}
              >
                <Box aria-hidden="true" size={13} />
                Export 3D model (GLB, glTF, VTK)…
              </DropdownMenuItem>
            </DropdownMenuContent>
          </DropdownMenu>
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

      <ContextMenu modal={false}>
        <ContextMenuTrigger asChild>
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
              aria-roledescription="interactive 3D dispersion surface"
              style={{
                position: "absolute",
                inset: 0,
                width: "100%",
                height: "100%",
                display: "block",
                cursor: "grab",
              }}
              onPointerDown={onPointerDown}
              onPointerMove={onPointerMove}
              onPointerUp={onPointerUp}
              onPointerCancel={onPointerCancel}
              onLostPointerCapture={onPointerCancel}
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
                    elevationDeg: Math.max(-85, state.elevationDeg - stepEl),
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
                } else if (event.key === "Escape") {
                  event.preventDefault();
                  dispersionModuleStore.setSelectedPoint(null);
                }
              }}
              aria-label="Interactive 3D dispersion surface canvas (use Arrow keys to orbit, +/- to zoom, Home to reset, Alt+wheel to zoom)"
            />
          </div>
        </ContextMenuTrigger>
        <ContextMenuContent>
          <ContextMenuItem onSelect={() => dispersionModuleStore.openExportDialog("3d", "png")}>
            <Camera aria-hidden="true" size={14} />
            Export PNG (2D)…
          </ContextMenuItem>
          <ContextMenuItem onSelect={() => dispersionModuleStore.openExportDialog("3d", "3d")}>
            <Box aria-hidden="true" size={14} />
            Export 3D model…
          </ContextMenuItem>
        </ContextMenuContent>
      </ContextMenu>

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
        {scene.domain.showSurface && (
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
              }
            }}
            valueText={(v) => formatScientificNumber(v, 2, "GHz")}
          />
          <span style={{ whiteSpace: "nowrap", flexShrink: 0 }}>
            {formatScientificNumber(f0GHz, 2, "GHz")}
          </span>
        </div>
        )}
        <div style={{ display: "flex", alignItems: "center", gap: "var(--fm-space-3)", flexWrap: "wrap" }}>
          {bundle.analyticVisible && bundle.isAnalyticModel && (
            <span>Model f(0) = {formatScientificNumber(bundle.fKittelGHz, 2, "GHz")}</span>
          )}
          {scene.clipped1DPointCount > 0 && (
            <span>{scene.clipped1DPointCount} points outside view</span>
          )}
          {showSimulationPoints && bundle.simulated1DPoints.some((p) => p.kxRadPerUm !== undefined) && (
            <span>
              {scene.domain.referenceAzimuthDeg != null
                ? `In-plane reference at ${formatScientificNumber(scene.domain.referenceAzimuthDeg, 1, "°")}`
                : `Points projected onto ${kAxisLabelPair}`}
            </span>
          )}
          {selectedPoint && (
            <span>
              <em style={{ fontFamily: "var(--fm-font-symbol)" }}>k</em>* = (
              {formatScientificNumber(selectedPoint.kzRadPerUm, 2)},{" "}
              {formatScientificNumber(selectedPoint.kyRadPerUm, 2)}) rad/μm ·{" "}
              {formatScientificNumber(selectedPoint.freqGHz, 3, "GHz")}
            </span>
          )}
        </div>
      </footer>

      {exportDialogOpen ? (
        <Plot3DExportDialog
          description={`3D Dispersion f(${kAxisLabelPair}) · ${bundle.provenanceBadge}`}
          initialMode={exportDialogMode}
          model3DConfig={model3DExportConfig}
          onOpenChange={(open) => {
            if (!open) dispersionModuleStore.closeExportDialog();
          }}
          open
          pngConfig={pngExportConfig}
          suggestedFilenameStem={meshSummary.suggestedFilenameStem}
          title="Export 3D Dispersion"
        />
      ) : null}
    </section>
  );
}

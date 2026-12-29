"use client";

import { useCallback, useEffect, useRef, useState, type CSSProperties, type JSX, type MouseEvent } from "react";

import type { EChartsOption } from "echarts";

import {
  minMaxFinite,
  resolveScientificChartPalette,
  ScientificEChart,
  type ResolvedChartThemePalette,
} from "@/shared/charts/ScientificEChart";
import { useThemeRevision } from "@/shared/charts/useThemeRevision";

import { magneticTexturesStore, useMagneticTexturesSelector } from "../magneticTexturesStore";
import type { MagneticLatticeSnapshot } from "../magneticTexturesTypes";

const BRAGG_TABLE_LABELS = {
  "--fm-magtex-label-2": '"k_x (rad/μm)"',
  "--fm-magtex-label-3": '"k_y (rad/μm)"',
  "--fm-magtex-label-4": '"|k| (rad/μm)"',
  "--fm-magtex-label-5": '"S_R(k)"',
} as CSSProperties;

function computeLatticeBounds(lattice: MagneticLatticeSnapshot) {
  const xs: number[] = [];
  const ys: number[] = [];
  for (const s of lattice.sites) {
    xs.push(s.xM);
    ys.push(s.yM);
    for (const [vx, vy] of s.voronoiPolygonM) {
      xs.push(vx);
      ys.push(vy);
    }
  }
  const bx = minMaxFinite(xs) ?? { min: 0, max: 1e-7 };
  const by = minMaxFinite(ys) ?? { min: 0, max: 1e-7 };
  const pad = 16e-9;
  return {
    xMin: bx.min - pad,
    xMax: bx.max + pad,
    yMin: by.min - pad,
    yMax: by.max + pad,
  };
}

export function LatticeDomainView(): JSX.Element {
  const lattice = useMagneticTexturesSelector((s) => s.lattice);
  const themeRevision = useThemeRevision();
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const [selectedSiteIdx, setSelectedSiteIdx] = useState<number | null>(14);
  const [showDiskDisplacement, setShowDiskDisplacement] = useState(true);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    const palette = resolveScientificChartPalette(canvas);
    const w = canvas.width;
    const h = canvas.height;
    ctx.clearRect(0, 0, w, h);

    const bounds = computeLatticeBounds(lattice);
    const spanX = Math.max(1e-12, bounds.xMax - bounds.xMin);
    const spanY = Math.max(1e-12, bounds.yMax - bounds.yMin);
    const scale = Math.min((w - 32) / spanX, (h - 32) / spanY);
    const ox = 16 + (w - 32 - spanX * scale) * 0.5;
    const oy = 16 + (h - 32 - spanY * scale) * 0.5;

    const toPx = (xM: number, yM: number): readonly [number, number] => [
      ox + (xM - bounds.xMin) * scale,
      h - (oy + (yM - bounds.yMin) * scale),
    ];

    // 1. Voronoi polygons (boundary cells dashed & excluded from bulk defect count)
    for (const site of lattice.sites) {
      if (site.voronoiPolygonM.length < 3) continue;
      ctx.save();
      ctx.beginPath();
      site.voronoiPolygonM.forEach(([vx, vy], idx) => {
        const [px, py] = toPx(vx, vy);
        if (idx === 0) ctx.moveTo(px, py);
        else ctx.lineTo(px, py);
      });
      ctx.closePath();

      if (site.defectRole === "defect_5") {
        ctx.fillStyle = palette.danger;
        ctx.globalAlpha = 0.22;
        ctx.fill();
      } else if (site.defectRole === "defect_7") {
        ctx.fillStyle = palette.info;
        ctx.globalAlpha = 0.22;
        ctx.fill();
      } else if (!site.isBoundaryCell) {
        ctx.fillStyle = palette.success;
        ctx.globalAlpha = 0.08;
        ctx.fill();
      }

      ctx.globalAlpha = site.isBoundaryCell ? 0.4 : 0.85;
      ctx.strokeStyle = site.isBoundaryCell ? palette.textMuted : palette.borderControl;
      ctx.lineWidth = selectedSiteIdx === site.siteIndex ? 2 : 1;
      if (site.isBoundaryCell) ctx.setLineDash([4, 3]);
      ctx.stroke();
      ctx.restore();
    }

    // 2. Delaunay neighbor graph edges
    ctx.save();
    ctx.strokeStyle = palette.borderSubtle;
    ctx.lineWidth = 1;
    for (const [i, j] of lattice.delaunayEdges) {
      const a = lattice.sites[i];
      const b = lattice.sites[j];
      if (!a || !b) continue;
      const [ax, ay] = toPx(a.xM, a.yM);
      const [bx, by] = toPx(b.xM, b.yM);
      ctx.beginPath();
      ctx.moveTo(ax, ay);
      ctx.lineTo(bx, by);
      ctx.stroke();
    }
    ctx.restore();

    // 3. Geometric disk center -> displaced core vectors & defect markers
    for (const site of lattice.sites) {
      const [cx, cy] = toPx(site.xM, site.yM);
      if (
        showDiskDisplacement &&
        site.diskCenterXM != null &&
        site.diskCenterYM != null
      ) {
        const [dx, dy] = toPx(site.diskCenterXM, site.diskCenterYM);
        ctx.save();
        ctx.strokeStyle = palette.warning;
        ctx.lineWidth = 1.4;
        ctx.beginPath();
        ctx.moveTo(dx, dy);
        ctx.lineTo(cx, cy);
        ctx.stroke();
        ctx.fillStyle = palette.textMuted;
        ctx.fillRect(dx - 2, dy - 2, 4, 4);
        ctx.restore();
      }

      ctx.save();
      const rPx = site.defectRole === "defect_5" || site.defectRole === "defect_7" ? 7 : 4.5;
      ctx.fillStyle =
        site.defectRole === "defect_5"
          ? palette.danger
          : site.defectRole === "defect_7"
            ? palette.info
            : site.isBoundaryCell
              ? palette.textMuted
              : palette.accent;
      ctx.beginPath();
      ctx.arc(cx, cy, rPx, 0, Math.PI * 2);
      ctx.fill();

      if (site.defectRole === "defect_5" || site.defectRole === "defect_7") {
        ctx.fillStyle = palette.textPrimary;
        ctx.font = `600 10px ${palette.monoFontFamily}`;
        ctx.textAlign = "center";
        ctx.textBaseline = "bottom";
        ctx.fillText(site.defectRole === "defect_5" ? "z=5" : "z=7", cx, cy - 8);
      }
      ctx.restore();
    }
  }, [lattice, selectedSiteIdx, showDiskDisplacement, themeRevision]);

  const handleCanvasClick = (event: MouseEvent<HTMLCanvasElement>) => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const rect = canvas.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) return;
    const px = ((event.clientX - rect.left) / rect.width) * canvas.width;
    const py = ((event.clientY - rect.top) / rect.height) * canvas.height;

    const bounds = computeLatticeBounds(lattice);
    const spanX = Math.max(1e-12, bounds.xMax - bounds.xMin);
    const spanY = Math.max(1e-12, bounds.yMax - bounds.yMin);
    const scale = Math.min((canvas.width - 32) / spanX, (canvas.height - 32) / spanY);
    const ox = 16 + (canvas.width - 32 - spanX * scale) * 0.5;
    const oy = 16 + (canvas.height - 32 - spanY * scale) * 0.5;

    let bestIdx: number | null = null;
    let bestDist = 18;
    for (const site of lattice.sites) {
      const sx = ox + (site.xM - bounds.xMin) * scale;
      const sy = canvas.height - (oy + (site.yM - bounds.yMin) * scale);
      const d = Math.hypot(px - sx, py - sy);
      if (d <= bestDist) {
        bestDist = d;
        bestIdx = site.siteIndex;
      }
    }
    if (bestIdx !== null) {
      setSelectedSiteIdx(bestIdx);
      const site = lattice.sites[bestIdx];
      if (site) {
        magneticTexturesStore.patchState({
          statusMessage: `Selected lattice site #${site.siteIndex} (${site.trackId}, z=${site.coordinationNumber}, |ψ₆|=${site.psi6Abs.toFixed(3)}, ${site.defectRole}).`,
        });
      }
    }
  };

  const pairOptionBuilder = useCallback(
    (palette: ResolvedChartThemePalette): EChartsOption => ({
      animation: false,
      backgroundColor: "transparent",
      tooltip: {
        trigger: "axis",
        backgroundColor: palette.tooltipBackground,
        borderColor: palette.borderControl,
        textStyle: { color: palette.textPrimary, fontFamily: palette.monoFontFamily, fontSize: 10 },
      },
      grid: { left: 52, right: 16, top: 20, bottom: 38 },
      xAxis: {
        type: "value",
        name: "Pair distance r (nm)",
        nameLocation: "middle",
        nameGap: 24,
        axisLine: { lineStyle: { color: palette.borderControl } },
        splitLine: { lineStyle: { color: palette.borderSubtle } },
        axisLabel: { color: palette.textSecondary, fontFamily: palette.monoFontFamily, fontSize: 10 },
      },
      yAxis: {
        type: "value",
        name: "Pair correlation g(r)",
        nameLocation: "middle",
        nameGap: 36,
        axisLine: { lineStyle: { color: palette.borderControl } },
        splitLine: { lineStyle: { color: palette.borderSubtle } },
        axisLabel: { color: palette.textSecondary, fontFamily: palette.monoFontFamily, fontSize: 10 },
      },
      series: [
        {
          name: "g(r)",
          type: "line",
          showSymbol: false,
          lineStyle: { color: palette.accent, width: 2 },
          data: lattice.pairCorrelationR_M.map((r, i) => [
            Number((r * 1e9).toFixed(2)),
            Number((lattice.pairCorrelationG[i] ?? 0).toFixed(4)),
          ]),
        },
      ],
    }),
    [lattice],
  );

  const collectiveOptionBuilder = useCallback(
    (palette: ResolvedChartThemePalette): EChartsOption => ({
      animation: false,
      backgroundColor: "transparent",
      legend: { top: 0, textStyle: { color: palette.textSecondary, fontSize: 10 } },
      tooltip: {
        trigger: "axis",
        backgroundColor: palette.tooltipBackground,
        borderColor: palette.borderControl,
        textStyle: { color: palette.textPrimary, fontFamily: palette.monoFontFamily, fontSize: 10 },
      },
      grid: { left: 56, right: 16, top: 32, bottom: 38 },
      xAxis: {
        type: "value",
        name: "Time t (ns)",
        nameLocation: "middle",
        nameGap: 24,
        axisLine: { lineStyle: { color: palette.borderControl } },
        splitLine: { lineStyle: { color: palette.borderSubtle } },
        axisLabel: { color: palette.textSecondary, fontFamily: palette.monoFontFamily, fontSize: 10 },
      },
      yAxis: {
        type: "value",
        name: "RMS displacement (nm)",
        nameLocation: "middle",
        nameGap: 40,
        axisLine: { lineStyle: { color: palette.borderControl } },
        splitLine: { lineStyle: { color: palette.borderSubtle } },
        axisLabel: { color: palette.textSecondary, fontFamily: palette.monoFontFamily, fontSize: 10 },
      },
      series: [
        {
          name: "Lab-frame CoM drift",
          type: "line",
          showSymbol: false,
          lineStyle: { color: palette.warning, width: 1.8, type: "dashed" },
          data: lattice.collectiveTimeS.map((t, i) => [
            t * 1e9,
            (lattice.labDriftRmsM[i] ?? 0) * 1e9,
          ]),
        },
        {
          name: "Comoving phonon residual δR_i",
          type: "line",
          showSymbol: false,
          lineStyle: { color: palette.live, width: 2.2 },
          data: lattice.collectiveTimeS.map((t, i) => [
            t * 1e9,
            (lattice.comovingResidualRmsM[i] ?? 0) * 1e9,
          ]),
        },
      ],
    }),
    [lattice],
  );

  const selectedSite = selectedSiteIdx !== null ? lattice.sites[selectedSiteIdx] ?? null : null;

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: "var(--fm-space-3)" }}>
      <section className="fm-magtex-card" aria-label="Orientational order and defect metrics">
        <div className="fm-magtex-card__header">
          <h3 className="fm-magtex-card__title">
            Skyrmion / Vortex Lattice Order &amp; Topological Defects
          </h3>
          <span className="fm-magtex-pill fm-magtex-pill--qualified">
            Boundary cells excluded: {lattice.boundaryExcludedCount}
          </span>
        </div>
        <div className="fm-magtex-invariants">
          <span className="fm-magtex-invariant-item" title="Magnitude of complex population mean |⟨ψ₆⟩| (global orientational alignment)">
            <span className="fm-magtex-sym">|⟨ψ₆⟩|</span>
            <span className="fm-magtex-num">{lattice.globalPsi6Abs.toFixed(3)}</span>
          </span>
          <span className="fm-magtex-invariant-item" title="Population mean of local magnitudes ⟨|ψ₆|⟩ (polycrystal-safe local hexatic order)">
            <span className="fm-magtex-sym">⟨|ψ₆|⟩</span>
            <span className="fm-magtex-num">{lattice.meanLocalPsi6Abs.toFixed(3)}</span>
          </span>
          <span className="fm-magtex-invariant-item" title="Population mean of local tetragonal magnitudes ⟨|ψ₄|⟩">
            <span className="fm-magtex-sym">⟨|ψ₄|⟩</span>
            <span className="fm-magtex-num">{Number.isFinite(lattice.meanLocalPsi4Abs) ? lattice.meanLocalPsi4Abs.toFixed(3) : "—"}</span>
          </span>
          <span className="fm-magtex-invariant-item" title="Mean nearest-neighbor lattice constant a₀">
            <span className="fm-magtex-sym">a₀</span>
            <span className="fm-magtex-num">
              {Number.isFinite(lattice.latticeConstantMeanM) ? (lattice.latticeConstantMeanM * 1e9).toFixed(1) : "—"} nm
            </span>
          </span>
          <span className="fm-magtex-invariant-item" title="Interior 5-fold and 7-fold disclinations">
            <span>Bulk 5 / 7 defects</span>
            <span className="fm-magtex-num">
              {lattice.bulkDefect5Count} / {lattice.bulkDefect7Count} ({lattice.disclination57Pairs} pair)
            </span>
          </span>
        </div>
      </section>

      <div className="fm-magtex-grid-2">
        <section
          className="fm-magtex-card fm-magtex-region"
          aria-label="Voronoi Delaunay and 5-7 defect map"
        >
          <div className="fm-magtex-card__header">
            <div>
              <h3 className="fm-magtex-card__title">Voronoi / Delaunay &amp; 5–7 Disclination Map</h3>
              <p className="fm-magtex-card__subtitle">
                Dashed cells lie on the finite boundary and are excluded from bulk disclination statistics.
              </p>
            </div>
            <label style={{ display: "inline-flex", alignItems: "center", gap: "var(--fm-space-1)" }}>
              <input
                type="checkbox"
                checked={showDiskDisplacement}
                onChange={(e) => setShowDiskDisplacement(e.target.checked)}
              />
              <span>Disk center → core shift</span>
            </label>
          </div>

          <div className="fm-magtex-canvas-box">
            <canvas
              ref={canvasRef}
              width={480}
              height={300}
              data-testid="magtex-lattice-voronoi-canvas"
              style={{ display: "block", inlineSize: "100%", blockSize: "auto", cursor: "pointer" }}
              onClick={handleCanvasClick}
            />
          </div>

          {selectedSite ? (
            <p className="fm-magtex-card__subtitle" data-testid="magtex-selected-lattice-site">
              Selected site <span className="fm-magtex-mono">#{selectedSite.siteIndex}</span> (
              <span className="fm-magtex-mono">{selectedSite.trackId}</span>): coordination{" "}
              <span className="fm-magtex-mono">z = {selectedSite.coordinationNumber}</span>,{" "}
              <span className="fm-magtex-mono">|ψ₆| = {selectedSite.psi6Abs.toFixed(3)}</span>, role{" "}
              <span className="fm-magtex-mono">{selectedSite.defectRole}</span>.
            </p>
          ) : null}
        </section>

        <section className="fm-magtex-card fm-magtex-region" aria-label="Pair correlation g(r)">
          <h3 className="fm-magtex-card__title">Radial Pair Correlation g(r)</h3>
          <ScientificEChart
            ariaLabel="Lattice radial pair correlation g(r)"
            height={250}
            optionBuilder={pairOptionBuilder}
          />
        </section>
      </div>

      <div className="fm-magtex-grid-2">
        <section
          className="fm-magtex-card fm-magtex-region"
          aria-label="Lab drift versus comoving collective displacements"
        >
          <h3 className="fm-magtex-card__title">
            Collective Drift vs Comoving Phonon Residuals
          </h3>
          <ScientificEChart
            ariaLabel="Population lab drift versus comoving residuals"
            height={230}
            optionBuilder={collectiveOptionBuilder}
          />
        </section>

        <section
          className="fm-magtex-card fm-magtex-region"
          aria-label="Static structure factor Bragg peaks"
        >
          <h3 className="fm-magtex-card__title">Point-Pattern Bragg Peaks S_R(k)</h3>
          <div
            className="fm-magtex-table-wrap"
            tabIndex={0}
            role="region"
            aria-labelledby="magtex-bragg-caption"
          >
            <table className="fm-magtex-table" style={BRAGG_TABLE_LABELS}>
              <caption id="magtex-bragg-caption">
                Reciprocal-space Bragg peaks extracted from core positions R_i
              </caption>
              <thead>
                <tr>
                  <th scope="col">Peak</th>
                  <th scope="col">k_x (rad/μm)</th>
                  <th scope="col">k_y (rad/μm)</th>
                  <th scope="col">|k| (rad/μm)</th>
                  <th scope="col">S_R(k)</th>
                </tr>
              </thead>
              <tbody>
                {lattice.structureFactorS.map((sVal, idx) => {
                  const kx = (lattice.structureFactorKxRadPerM[idx] ?? 0) * 1e-6;
                  const ky = (lattice.structureFactorKyRadPerM[idx] ?? 0) * 1e-6;
                  const peakKey = `bragg-${kx.toFixed(4)}-${ky.toFixed(4)}-${sVal.toFixed(4)}`;
                  return (
                    <tr key={peakKey}>
                      <th scope="row">G_{idx + 1}</th>
                      <td className="fm-magtex-mono">{kx.toFixed(2)}</td>
                      <td className="fm-magtex-mono">{ky.toFixed(2)}</td>
                      <td className="fm-magtex-mono">{Math.hypot(kx, ky).toFixed(2)}</td>
                      <td className="fm-magtex-mono">{sVal.toFixed(2)}</td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        </section>
      </div>
    </div>
  );
}

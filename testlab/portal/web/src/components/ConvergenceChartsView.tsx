import { Activity, AlertTriangle, CheckCircle2, LineChart, RefreshCw, TrendingDown } from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import type {
  StudyConvergenceResponse,
  StudyResultsComparisonResponse,
} from "@testlab/contracts";
import { testlabApi } from "../api/client";
import {
  fidelityStatusLabel,
  formatBytes,
  formatDurationMs,
  formatScientific,
  getSeriesColor,
  physicsVerdictLabel,
} from "../model/v3Helpers";

export interface ConvergenceChartsViewProps {
  readonly scenarioId: string;
  readonly campaignId: string | null;
  readonly refreshNonce?: number;
}

type ResultsSubView = "trajectories" | "convergence";

function readThemePalette() {
  const styles = getComputedStyle(document.documentElement);
  return {
    bg: styles.getPropertyValue("--fm-surface-elevated").trim() || "#1e1e2e",
    grid: styles.getPropertyValue("--fm-border-subtle").trim() || "#313244",
    axis: styles.getPropertyValue("--fm-border-strong").trim() || "#585b70",
    text: styles.getPropertyValue("--fm-text-secondary").trim() || "#a6adc8",
    textPrimary: styles.getPropertyValue("--fm-text-primary").trim() || "#cdd6f4",
    okBand: "rgba(166, 227, 161, 0.14)",
    okLine: "rgba(166, 227, 161, 0.65)",
  };
}

export function ConvergenceChartsView(props: ConvergenceChartsViewProps) {
  const [subView, setSubView] = useState<ResultsSubView>("trajectories");
  const [comparison, setComparison] = useState<StudyResultsComparisonResponse | null>(null);
  const [convergence, setConvergence] = useState<StudyConvergenceResponse | null>(null);
  const [selectedMetric, setSelectedMetric] = useState<string>("");
  const [baselineRunId, setBaselineRunId] = useState<string>("");
  const [residualScale, setResidualScale] = useState<"linear" | "log10">("linear");
  const [hiddenRunIds, setHiddenRunIds] = useState<Record<string, boolean>>({});
  const [hoverIdx, setHoverIdx] = useState<number | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  const trajCanvasRef = useRef<HTMLCanvasElement | null>(null);
  const resCanvasRef = useRef<HTMLCanvasElement | null>(null);
  const convCanvasRef = useRef<HTMLCanvasElement | null>(null);

  const loadData = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const [cmp, conv] = await Promise.all([
        testlabApi.compareStudyResults(props.scenarioId, {
          campaignId: props.campaignId,
          metric: selectedMetric || undefined,
          baselineRunId: baselineRunId || undefined,
        }),
        testlabApi.getStudyConvergence(props.scenarioId, {
          campaignId: props.campaignId,
          metric: selectedMetric || undefined,
        }),
      ]);
      setComparison(cmp);
      setConvergence(conv);
      if (!selectedMetric && cmp.metric_key) {
        setSelectedMetric(cmp.metric_key);
      }
      if (!baselineRunId && cmp.baseline_run_id) {
        setBaselineRunId(cmp.baseline_run_id);
      }
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setLoading(false);
    }
  }, [props.scenarioId, props.campaignId, selectedMetric, baselineRunId]);

  useEffect(() => {
    void loadData();
  }, [loadData, props.refreshNonce]);

  const visibleChannels = useMemo(
    () => (comparison?.channels ?? []).filter((ch) => !hiddenRunIds[ch.run_id]),
    [comparison, hiddenRunIds],
  );

  // Draw synchronized Trajectory & Residual Canvas 2D charts
  useEffect(() => {
    if (subView !== "trajectories" || !comparison) return;
    const xs = comparison.x_values;
    if (xs.length < 2) return;

    const palette = readThemePalette();
    const dpr = Math.min(2, window.devicePixelRatio || 1);

    const drawLineChart = (
      canvas: HTMLCanvasElement | null,
      mode: "trajectory" | "residual",
    ) => {
      if (!canvas) return;
      const cssW = canvas.clientWidth || 760;
      const cssH = canvas.clientHeight || 220;
      canvas.width = Math.round(cssW * dpr);
      canvas.height = Math.round(cssH * dpr);
      const ctx = canvas.getContext("2d");
      if (!ctx) return;
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);

      const pad = { top: 18, right: 20, bottom: 32, left: 66 };
      const plotW = Math.max(40, cssW - pad.left - pad.right);
      const plotH = Math.max(40, cssH - pad.top - pad.bottom);

      ctx.fillStyle = palette.bg;
      ctx.fillRect(0, 0, cssW, cssH);

      const xMin = xs[0]!;
      const xMax = xs[xs.length - 1]!;
      const xSpan = Math.max(1e-30, xMax - xMin);

      const allY: number[] = [];
      for (const ch of visibleChannels) {
        const vals = mode === "trajectory" ? ch.y_values : ch.delta_values;
        for (const v of vals) {
          if (!Number.isFinite(v)) continue;
          if (mode === "residual" && residualScale === "log10") {
            allY.push(Math.log10(Math.max(1e-16, Math.abs(v))));
          } else {
            allY.push(v);
          }
        }
      }
      if (mode === "residual" && comparison.atol && comparison.atol > 0) {
        if (residualScale === "log10") {
          allY.push(Math.log10(comparison.atol));
        } else {
          allY.push(comparison.atol, -comparison.atol);
        }
      }

      let yMin = allY.length > 0 ? Math.min(...allY) : -1;
      let yMax = allY.length > 0 ? Math.max(...allY) : 1;
      if (Math.abs(yMax - yMin) < 1e-15) {
        yMin -= 1;
        yMax += 1;
      }
      const yMargin = (yMax - yMin) * 0.1;
      yMin -= yMargin;
      yMax += yMargin;

      const toX = (xv: number) => pad.left + ((xv - xMin) / xSpan) * plotW;
      const toY = (yv: number) => pad.top + (1 - (yv - yMin) / (yMax - yMin)) * plotH;

      // Horizontal grid lines & Y labels
      ctx.strokeStyle = palette.grid;
      ctx.lineWidth = 1;
      ctx.fillStyle = palette.text;
      ctx.font = "11px monospace";
      ctx.textAlign = "right";
      ctx.textBaseline = "middle";
      const yTicks = 4;
      for (let t = 0; t <= yTicks; t += 1) {
        const frac = t / yTicks;
        const yVal = yMin + frac * (yMax - yMin);
        const py = toY(yVal);
        ctx.beginPath();
        ctx.moveTo(pad.left, py);
        ctx.lineTo(pad.left + plotW, py);
        ctx.stroke();
        const label =
          mode === "residual" && residualScale === "log10"
            ? `1e${yVal.toFixed(1)}`
            : formatScientific(yVal, 2);
        ctx.fillText(label, pad.left - 8, py);
      }

      // X ticks
      ctx.textAlign = "center";
      ctx.textBaseline = "top";
      for (let t = 0; t <= 4; t += 1) {
        const xVal = xMin + (t / 4) * xSpan;
        const px = toX(xVal);
        ctx.beginPath();
        ctx.moveTo(px, pad.top);
        ctx.lineTo(px, pad.top + plotH);
        ctx.stroke();
        ctx.fillText(formatScientific(xVal, 2), px, pad.top + plotH + 6);
      }

      // Tolerance band on residual chart
      if (mode === "residual" && comparison.atol && comparison.atol > 0) {
        if (residualScale === "linear") {
          const yTop = Math.max(pad.top, toY(comparison.atol));
          const yBot = Math.min(pad.top + plotH, toY(-comparison.atol));
          ctx.fillStyle = palette.okBand;
          ctx.fillRect(pad.left, yTop, plotW, Math.max(2, yBot - yTop));
          ctx.strokeStyle = palette.okLine;
          ctx.setLineDash([5, 4]);
          ctx.beginPath();
          ctx.moveTo(pad.left, yTop);
          ctx.lineTo(pad.left + plotW, yTop);
          ctx.moveTo(pad.left, yBot);
          ctx.lineTo(pad.left + plotW, yBot);
          ctx.stroke();
          ctx.setLineDash([]);
        } else {
          const yTol = toY(Math.log10(comparison.atol));
          if (yTol >= pad.top && yTol <= pad.top + plotH) {
            ctx.strokeStyle = palette.okLine;
            ctx.setLineDash([5, 4]);
            ctx.beginPath();
            ctx.moveTo(pad.left, yTol);
            ctx.lineTo(pad.left + plotW, yTol);
            ctx.stroke();
            ctx.setLineDash([]);
          }
        }
      }

      // Plot each series
      comparison.channels.forEach((ch, idx) => {
        if (hiddenRunIds[ch.run_id]) return;
        const vals = mode === "trajectory" ? ch.y_values : ch.delta_values;
        if (vals.length === 0) return;
        const color = getSeriesColor(idx, ch.solver_engine);
        ctx.strokeStyle = color;
        ctx.lineWidth = ch.is_baseline ? 2.6 : 1.9;
        if (ch.is_baseline) ctx.setLineDash([6, 3]);
        ctx.beginPath();
        let started = false;
        for (let i = 0; i < Math.min(xs.length, vals.length); i += 1) {
          const rawV = vals[i]!;
          if (!Number.isFinite(rawV)) continue;
          const yVal =
            mode === "residual" && residualScale === "log10"
              ? Math.log10(Math.max(1e-16, Math.abs(rawV)))
              : rawV;
          const px = toX(xs[i]!);
          const py = toY(yVal);
          if (!started) {
            ctx.moveTo(px, py);
            started = true;
          } else {
            ctx.lineTo(px, py);
          }
        }
        ctx.stroke();
        ctx.setLineDash([]);
      });

      // Synchronized crosshair
      if (hoverIdx !== null && hoverIdx >= 0 && hoverIdx < xs.length) {
        const px = toX(xs[hoverIdx]!);
        ctx.strokeStyle = palette.textPrimary;
        ctx.lineWidth = 1;
        ctx.setLineDash([3, 3]);
        ctx.beginPath();
        ctx.moveTo(px, pad.top);
        ctx.lineTo(px, pad.top + plotH);
        ctx.stroke();
        ctx.setLineDash([]);
      }

      // Axis title
      ctx.fillStyle = palette.text;
      ctx.font = "11px sans-serif";
      ctx.textAlign = "right";
      ctx.fillText(
        `${comparison.x_label} [${comparison.x_unit}]`,
        pad.left + plotW,
        cssH - 6,
      );
    };

    drawLineChart(trajCanvasRef.current, "trajectory");
    drawLineChart(resCanvasRef.current, "residual");
  }, [comparison, visibleChannels, hiddenRunIds, residualScale, hoverIdx, subView]);

  // Draw Log-Log Convergence Canvas 2D chart
  useEffect(() => {
    if (subView !== "convergence" || !convergence || convergence.series.length === 0) return;
    const canvas = convCanvasRef.current;
    if (!canvas) return;
    const palette = readThemePalette();
    const dpr = Math.min(2, window.devicePixelRatio || 1);
    const cssW = canvas.clientWidth || 760;
    const cssH = canvas.clientHeight || 280;
    canvas.width = Math.round(cssW * dpr);
    canvas.height = Math.round(cssH * dpr);
    const ctx = canvas.getContext("2d");
    if (!ctx) return;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);

    const pad = { top: 22, right: 24, bottom: 38, left: 70 };
    const plotW = Math.max(40, cssW - pad.left - pad.right);
    const plotH = Math.max(40, cssH - pad.top - pad.bottom);

    ctx.fillStyle = palette.bg;
    ctx.fillRect(0, 0, cssW, cssH);

    const isInverseGrid =
      convergence.sweep_param_name.toLowerCase() === "nx" ||
      convergence.sweep_param_name.toLowerCase() === "n";

    const logXs: number[] = [];
    const logYs: number[] = [];
    for (const s of convergence.series) {
      for (const pt of s.points) {
        const hVal = isInverseGrid && pt.param_value > 0 ? 1 / pt.param_value : pt.param_value;
        if (hVal > 0 && pt.error >= 0) {
          logXs.push(Math.log10(hVal));
          logYs.push(Math.log10(Math.max(1e-16, pt.error)));
        }
      }
    }
    if (convergence.threshold && convergence.threshold > 0) {
      logYs.push(Math.log10(convergence.threshold));
    }
    if (logXs.length === 0) return;

    let xMin = Math.min(...logXs) - 0.15;
    let xMax = Math.max(...logXs) + 0.15;
    let yMin = Math.min(...logYs) - 0.4;
    let yMax = Math.max(...logYs) + 0.4;
    if (xMax <= xMin) {
      xMin -= 0.5;
      xMax += 0.5;
    }

    const toX = (lx: number) => pad.left + ((lx - xMin) / (xMax - xMin)) * plotW;
    const toY = (ly: number) => pad.top + (1 - (ly - yMin) / (yMax - yMin)) * plotH;

    // Grid
    ctx.strokeStyle = palette.grid;
    ctx.fillStyle = palette.text;
    ctx.font = "11px monospace";
    ctx.textAlign = "right";
    ctx.textBaseline = "middle";
    for (let t = 0; t <= 4; t += 1) {
      const ly = yMin + (t / 4) * (yMax - yMin);
      const py = toY(ly);
      ctx.beginPath();
      ctx.moveTo(pad.left, py);
      ctx.lineTo(pad.left + plotW, py);
      ctx.stroke();
      ctx.fillText(`1e${ly.toFixed(1)}`, pad.left - 8, py);
    }

    ctx.textAlign = "center";
    ctx.textBaseline = "top";
    for (let t = 0; t <= 4; t += 1) {
      const lx = xMin + (t / 4) * (xMax - xMin);
      const px = toX(lx);
      ctx.beginPath();
      ctx.moveTo(px, pad.top);
      ctx.lineTo(px, pad.top + plotH);
      ctx.stroke();
      ctx.fillText(Math.pow(10, lx).toPrecision(2), px, pad.top + plotH + 6);
    }

    // Reference O(h^2) slope dashed guide
    const refX0 = xMin + 0.15 * (xMax - xMin);
    const refX1 = xMax - 0.15 * (xMax - xMin);
    const refY1 = yMax - 0.18 * (yMax - yMin);
    const refY0 = refY1 - 2.0 * (refX1 - refX0);
    ctx.strokeStyle = palette.axis;
    ctx.setLineDash([4, 4]);
    ctx.beginPath();
    ctx.moveTo(toX(refX0), toY(Math.max(yMin, refY0)));
    ctx.lineTo(toX(refX1), toY(refY1));
    ctx.stroke();
    ctx.setLineDash([]);
    ctx.fillStyle = palette.text;
    ctx.textAlign = "left";
    ctx.fillText("O(h²)", toX(refX1) - 28, toY(refY1) - 14);

    // Threshold line
    if (convergence.threshold && convergence.threshold > 0) {
      const ty = toY(Math.log10(convergence.threshold));
      if (ty >= pad.top && ty <= pad.top + plotH) {
        ctx.strokeStyle = palette.okLine;
        ctx.setLineDash([6, 4]);
        ctx.beginPath();
        ctx.moveTo(pad.left, ty);
        ctx.lineTo(pad.left + plotW, ty);
        ctx.stroke();
        ctx.setLineDash([]);
        ctx.fillStyle = palette.okLine;
        ctx.fillText(`Próg ≤ ${formatScientific(convergence.threshold, 1)}`, pad.left + 8, ty - 12);
      }
    }

    // Plot convergence curves
    convergence.series.forEach((s, idx) => {
      const color = getSeriesColor(idx, s.solver_engine);
      const pts = s.points
        .map((pt) => {
          const hVal = isInverseGrid && pt.param_value > 0 ? 1 / pt.param_value : pt.param_value;
          return {
            px: toX(Math.log10(Math.max(1e-16, hVal))),
            py: toY(Math.log10(Math.max(1e-16, pt.error))),
          };
        });
      if (pts.length === 0) return;
      ctx.strokeStyle = color;
      ctx.fillStyle = color;
      ctx.lineWidth = 2.2;
      ctx.beginPath();
      pts.forEach((p, i) => {
        if (i === 0) ctx.moveTo(p.px, p.py);
        else ctx.lineTo(p.px, p.py);
      });
      ctx.stroke();
      for (const p of pts) {
        ctx.beginPath();
        ctx.arc(p.px, p.py, 4.5, 0, Math.PI * 2);
        ctx.fill();
      }
    });
  }, [convergence, subView]);

  const handleCanvasPointerMove = (e: React.PointerEvent<HTMLCanvasElement>) => {
    if (!comparison || comparison.x_values.length < 2) return;
    const rect = e.currentTarget.getBoundingClientRect();
    const padLeft = 66;
    const padRight = 20;
    const plotW = Math.max(1, rect.width - padLeft - padRight);
    const relX = (e.clientX - rect.left - padLeft) / plotW;
    if (relX < 0 || relX > 1) {
      setHoverIdx(null);
      return;
    }
    const idx = Math.round(relX * (comparison.x_values.length - 1));
    setHoverIdx(Math.max(0, Math.min(comparison.x_values.length - 1, idx)));
  };

  return (
    <div className="tl-results-workspace" data-testid="convergence-charts-view">
      {/* Sub-navigation & controls */}
      <div className="tl-surface-card">
        <div className="tl-results-toolbar">
          <div className="tl-subtabs-bar" role="tablist" aria-label="Widoki wyników i zbieżności" style={{ borderBottom: 0, padding: 0 }}>
            <button
              type="button"
              role="tab"
              aria-selected={subView === "trajectories"}
              className="tl-center-tab"
              onClick={() => setSubView("trajectories")}
              data-testid="results-subtab-trajectories"
            >
              <LineChart size={13} aria-hidden="true" />
              <span>Porównanie przebiegów i rezyduów</span>
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={subView === "convergence"}
              className="tl-center-tab"
              onClick={() => setSubView("convergence")}
              data-testid="results-subtab-convergence"
            >
              <TrendingDown size={13} aria-hidden="true" />
              <span>Zbieżność (Δt / h)</span>
            </button>
          </div>

          <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
            {comparison && comparison.available_metrics.length > 0 ? (
              <label className="tl-inline-control">
                <span>Metryka:</span>
                <select
                  className="tl-select"
                  value={selectedMetric || comparison.metric_key}
                  onChange={(e) => setSelectedMetric(e.target.value)}
                >
                  {comparison.available_metrics.map((m) => (
                    <option key={m} value={m}>
                      {m}
                    </option>
                  ))}
                </select>
              </label>
            ) : null}

            {subView === "trajectories" && comparison && comparison.channels.length > 0 ? (
              <>
                <label className="tl-inline-control">
                  <span>Baseline:</span>
                  <select
                    className="tl-select"
                    value={baselineRunId || comparison.baseline_run_id || ""}
                    onChange={(e) => setBaselineRunId(e.target.value)}
                  >
                    {comparison.channels.map((ch) => (
                      <option key={ch.run_id} value={ch.run_id}>
                        {ch.label} ({ch.run_id.slice(0, 10)})
                      </option>
                    ))}
                  </select>
                </label>

                <button
                  type="button"
                  className="fm-button fm-button--secondary"
                  style={{ fontSize: 11.5, paddingInline: 10 }}
                  onClick={() =>
                    setResidualScale((prev) => (prev === "linear" ? "log10" : "linear"))
                  }
                >
                  Skala Δ: {residualScale === "linear" ? "Liniowa" : "Log₁₀ |Δ|"}
                </button>
              </>
            ) : null}

            <button
              type="button"
              className="fm-button fm-button--secondary"
              style={{ fontSize: 11.5, paddingInline: 9 }}
              onClick={() => void loadData()}
            >
              <RefreshCw size={12} aria-hidden="true" />
            </button>
          </div>
        </div>

        {error ? (
          <div className="tl-alert tl-alert--danger" role="alert" style={{ marginTop: 10 }}>
            {error}
          </div>
        ) : null}
      </div>

      {loading && !comparison ? (
        <div className="tl-surface-card" style={{ padding: 18 }}>
          <p style={{ margin: 0, fontSize: 12.5, color: "var(--fm-text-secondary)" }}>
            Ładowanie danych porównawczych i krzywych zbieżności…
          </p>
        </div>
      ) : subView === "trajectories" ? (
        <>
          {comparison && comparison.channels.length > 0 ? (
            <>
              {/* Legend & series toggles */}
              <div className="tl-surface-card">
                <div style={{ display: "flex", flexWrap: "wrap", gap: 6, marginBottom: 10 }}>
                  {comparison.channels.map((ch, idx) => {
                    const color = getSeriesColor(idx, ch.solver_engine);
                    const hidden = Boolean(hiddenRunIds[ch.run_id]);
                    return (
                      <button
                        key={ch.run_id}
                        type="button"
                        className={`tl-series-chip ${hidden ? "tl-series-chip--hidden" : ""}`}
                        onClick={() =>
                          setHiddenRunIds((prev) => ({ ...prev, [ch.run_id]: !prev[ch.run_id] }))
                        }
                      >
                        <span className="tl-series-dot" style={{ background: color }} />
                        <span>{ch.label}</span>
                        {ch.is_baseline ? <em>(baseline)</em> : null}
                      </button>
                    );
                  })}
                </div>

                {comparison.x_values.length >= 2 ? (
                  <div className="tl-charts-stack">
                    <div>
                      <div className="tl-chart-caption">
                        <strong>
                          Przebieg: <code>{comparison.metric_key}</code> [{comparison.y_unit}]
                        </strong>
                        {hoverIdx !== null ? (
                          <span className="tl-mono" style={{ fontSize: 11 }}>
                            {comparison.x_label} = {formatScientific(comparison.x_values[hoverIdx], 3)}{" "}
                            {comparison.x_unit}
                            {visibleChannels
                              .slice(0, 4)
                              .map(
                                (ch) =>
                                  ` · ${ch.label}: ${formatScientific(ch.y_values[hoverIdx], 4)}`,
                              )
                              .join("")}
                          </span>
                        ) : (
                          <span style={{ fontSize: 11, color: "var(--fm-text-muted)" }}>
                            Najedź kursorem, aby odczytać zsynchronizowane wartości
                          </span>
                        )}
                      </div>
                      <canvas
                        ref={trajCanvasRef}
                        className="tl-canvas-chart"
                        style={{ height: 220 }}
                        onPointerMove={handleCanvasPointerMove}
                        onPointerLeave={() => setHoverIdx(null)}
                      />
                    </div>

                    <div>
                      <div className="tl-chart-caption">
                        <strong>
                          Rezyduum Δ = kandydat − baseline ({residualScale === "linear" ? "liniowo" : "log₁₀ |Δ|"})
                        </strong>
                        {comparison.atol ? (
                          <span className="tl-pill tl-pill--ok tl-pill--mono">
                            Pas tolerancji ±{formatScientific(comparison.atol, 1)}
                          </span>
                        ) : null}
                      </div>
                      <canvas
                        ref={resCanvasRef}
                        className="tl-canvas-chart"
                        style={{ height: 185 }}
                        onPointerMove={handleCanvasPointerMove}
                        onPointerLeave={() => setHoverIdx(null)}
                      />
                    </div>
                  </div>
                ) : (
                  <p style={{ margin: "6px 0 0", fontSize: 12, color: "var(--fm-text-secondary)" }}>
                    Brak wielopunktowego artefaktu <code>series.json</code> / <code>table.txt</code>{" "}
                    dla tej kampanii — poniżej tabela porównawcza obserwabli skalarnych.
                  </p>
                )}
              </div>

              {/* Cross-solver KPI table */}
              <div className="tl-surface-card">
                <h4 style={{ margin: "0 0 10px", fontSize: 13.5, fontWeight: 600 }}>
                  Tabela parytetu między solverami ({comparison.channels.length} realizacji)
                </h4>
                <div className="tl-table-scroll" tabIndex={0} role="region" aria-label="Tabela porównania solverów">
                  <table className="tl-table">
                    <thead>
                      <tr>
                        <th scope="col">Realizacja</th>
                        <th scope="col">Max |Δ| (L∞)</th>
                        <th scope="col">L₂ / RMS</th>
                        <th scope="col">Budżet tol.</th>
                        <th scope="col">Czas / Speedup</th>
                        <th scope="col">Peak VRAM</th>
                        <th scope="col">Wierność</th>
                        <th scope="col">Werdykt fizyki</th>
                      </tr>
                    </thead>
                    <tbody>
                      {comparison.channels.map((ch, idx) => {
                        const fid = fidelityStatusLabel(ch.fidelity_status);
                        const phys = physicsVerdictLabel(ch.physics_verdict);
                        return (
                          <tr key={ch.run_id}>
                            <td>
                              <span
                                className="tl-series-dot"
                                style={{
                                  background: getSeriesColor(idx, ch.solver_engine),
                                  display: "inline-block",
                                  marginRight: 6,
                                }}
                              />
                              <strong>{ch.label}</strong>
                              {ch.is_baseline ? (
                                <span className="tl-pill" style={{ marginLeft: 6 }}>
                                  Baseline
                                </span>
                              ) : null}
                            </td>
                            <td className="tl-mono">{formatScientific(ch.max_abs_error, 3)}</td>
                            <td className="tl-mono">
                              {formatScientific(ch.l2_error, 2)} / {formatScientific(ch.rms_error, 2)}
                            </td>
                            <td className="tl-mono">
                              {ch.tolerance_budget_pct !== null
                                ? `${ch.tolerance_budget_pct.toFixed(1)}%`
                                : "—"}
                            </td>
                            <td className="tl-mono">
                              {formatDurationMs(ch.duration_ms)}
                              {ch.speedup_vs_baseline !== null
                                ? ` (${ch.speedup_vs_baseline.toFixed(2)}×)`
                                : ""}
                            </td>
                            <td className="tl-mono">{formatBytes(ch.vram_peak_bytes)}</td>
                            <td>
                              <span className={`tl-pill tl-pill--${fid.tone}`}>{fid.label}</span>
                            </td>
                            <td>
                              <span className={`tl-pill tl-pill--${phys.tone}`}>{phys.label}</span>
                            </td>
                          </tr>
                        );
                      })}
                    </tbody>
                  </table>
                </div>
              </div>
            </>
          ) : (
            <div className="tl-surface-card" style={{ padding: 18 }}>
              <p style={{ margin: 0, fontSize: 12.5, color: "var(--fm-text-secondary)" }}>
                Brak ukończonych prób do porównania. Uruchom kampanię w zakładce{" "}
                <strong>Graf i postęp</strong>.
              </p>
            </div>
          )}
        </>
      ) : (
        /* Sub-tab B: Log-Log Convergence */
        <div className="tl-surface-card" data-testid="convergence-loglog-panel">
          <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", marginBottom: 10, flexWrap: "wrap", gap: 8 }}>
            <div>
              <h4 style={{ margin: 0, fontSize: 13.5, fontWeight: 600 }}>
                Wykres zbieżności log₁₀–log₁₀: błąd <code>{convergence?.metric_key ?? "—"}</code>{" "}
                względem <code>{convergence?.sweep_param_name ?? "h"}</code>
              </h4>
              <p className="tl-surface-card__subtitle" style={{ marginTop: 2 }}>
                Rząd zbieżności obserwowany metodą najmniejszych kwadratów + wykrywanie plateau FP32.
              </p>
            </div>
            <div style={{ display: "flex", gap: 6, flexWrap: "wrap" }}>
              {(convergence?.series ?? []).map((s, idx) => (
                <span key={s.series_key} className="tl-series-chip">
                  <span
                    className="tl-series-dot"
                    style={{ background: getSeriesColor(idx, s.solver_engine) }}
                  />
                  <span>{s.label}</span>
                  <strong>
                    p = {s.observed_order_p !== null ? s.observed_order_p.toFixed(2) : "—"}
                  </strong>
                  {s.plateau_detected ? (
                    <span className="tl-pill tl-pill--warn">
                      <AlertTriangle size={10} aria-hidden="true" /> Plateau
                    </span>
                  ) : null}
                </span>
              ))}
            </div>
          </div>

          {convergence && convergence.series.length > 0 ? (
            <>
              <canvas
                ref={convCanvasRef}
                className="tl-canvas-chart"
                style={{ height: 280, marginBottom: 14 }}
              />
              <div className="tl-table-scroll" tabIndex={0} role="region" aria-label="Tabela punktów zbieżności">
                <table className="tl-table">
                  <thead>
                    <tr>
                      <th scope="col">Solver</th>
                      <th scope="col">Punkty ({convergence.sweep_param_name})</th>
                      <th scope="col">Obserwowany rząd p</th>
                      <th scope="col">Rzędy segmentów</th>
                      <th scope="col">Plateau FP32</th>
                      <th scope="col">Bramka najgęstsza</th>
                    </tr>
                  </thead>
                  <tbody>
                    {convergence.series.map((s) => (
                      <tr key={s.series_key}>
                        <td><strong>{s.label}</strong></td>
                        <td className="tl-mono">
                          {s.points
                            .map((p) => `${p.param_label}: ${formatScientific(p.error, 2)}`)
                            .join(" → ")}
                        </td>
                        <td className="tl-mono" style={{ fontWeight: 700 }}>
                          {s.observed_order_p !== null ? s.observed_order_p.toFixed(3) : "—"}
                        </td>
                        <td className="tl-mono">
                          {s.segment_orders.length > 0
                            ? s.segment_orders.map((v) => v.toFixed(2)).join(", ")
                            : "—"}
                        </td>
                        <td>
                          {s.plateau_detected ? (
                            <span className="tl-pill tl-pill--warn">Wykryto plateau</span>
                          ) : (
                            <span className="tl-pill tl-pill--ok">Brak</span>
                          )}
                        </td>
                        <td>
                          {s.finest_passed === true ? (
                            <span className="tl-pill tl-pill--ok">
                              <CheckCircle2 size={11} aria-hidden="true" /> PASS
                            </span>
                          ) : s.finest_passed === false ? (
                            <span className="tl-pill tl-pill--danger">FAIL</span>
                          ) : (
                            <span className="tl-pill">
                              <Activity size={11} aria-hidden="true" /> —
                            </span>
                          )}
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            </>
          ) : (
            <p style={{ margin: 0, fontSize: 12.5, color: "var(--fm-text-secondary)" }}>
              Brak wielopunktowych wyników sweepu (Δt lub nx) dla tego badania. Uruchom kampanię z
              wybranym sweepem zbieżności, aby wyliczyć rząd p.
            </p>
          )}
        </div>
      )}
    </div>
  );
}

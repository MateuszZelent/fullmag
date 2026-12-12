import { Activity, AlertTriangle, CheckCircle2, LineChart, RefreshCw, TrendingDown } from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";

import type {
  StudyConvergenceResponse,
  StudyResultsComparisonResponse,
} from "@testlab/contracts";
import { testlabApi } from "../api/client";
import {
  drawSeriesLine,
  fidelityStatusLabel,
  formatBytes,
  formatDurationMs,
  formatScientific,
  getSeriesColor,
  isInverseSweepParam,
  matchesCampaignResult,
  physicsVerdictLabel,
  sampleTrajectoryAtX,
} from "../model/v3Helpers";

export interface ConvergenceChartsViewProps {
  readonly scenarioId: string;
  readonly campaignId: string;
  readonly initialSubView?: "trajectories" | "convergence";
  readonly onSubViewChange?: (subView: "trajectories" | "convergence") => void;
  readonly refreshNonce?: number;
}

type ResultsSubView = "trajectories" | "convergence";

type ExtendedConvergencePoint = StudyConvergenceResponse["series"][number]["points"][number] & {
  readonly x_value?: number | null;
};

type ExtendedConvergenceResponse = StudyConvergenceResponse & {
  readonly x_axis_label?: string | null;
  readonly x_values?: readonly number[] | null;
  readonly inverse_param?: boolean | null;
};

const EMPTY_HIDDEN_RUN_IDS: Readonly<Record<string, boolean>> = {};

function readThemePalette() {
  const styles = getComputedStyle(document.documentElement);
  const isLight = document.documentElement.getAttribute("data-theme") === "light";
  return {
    bg: styles.getPropertyValue("--fm-bg-elevated").trim() || (isLight ? "#fbfbfd" : "#262638"),
    grid:
      styles.getPropertyValue("--fm-border-subtle").trim() ||
      (isLight ? "rgba(76, 79, 105, 0.14)" : "#313244"),
    axis: styles.getPropertyValue("--fm-border-strong").trim() || (isLight ? "#6c6f85" : "#7f849c"),
    text: styles.getPropertyValue("--fm-text-secondary").trim() || (isLight ? "#525570" : "#bac2de"),
    textPrimary:
      styles.getPropertyValue("--fm-text-primary").trim() || (isLight ? "#4c4f69" : "#cdd6f4"),
    okBand: isLight ? "rgba(52, 134, 34, 0.14)" : "rgba(166, 227, 161, 0.14)",
    okLine: styles.getPropertyValue("--fm-success").trim() || (isLight ? "#348622" : "#a6e3a1"),
  };
}

export function ConvergenceChartsView(props: ConvergenceChartsViewProps) {
  const scopeKey = `${props.scenarioId}::${props.campaignId}`;
  const [subView, setSubView] = useState<ResultsSubView>(props.initialSubView ?? "trajectories");
  useEffect(() => {
    if (props.initialSubView) {
      setSubView(props.initialSubView);
    }
  }, [props.initialSubView]);
  const handleSelectSubView = (next: ResultsSubView) => {
    setSubView(next);
    props.onSubViewChange?.(next);
  };
  const [results, setResults] = useState<{
    comparison: StudyResultsComparisonResponse;
    convergence: StudyConvergenceResponse;
    baseline: string;
  } | null>(null);
  const [errorMetric, setErrorMetric] = useState({ scopeKey, metric: "" });
  const selectedErrorMetric = errorMetric.scopeKey === scopeKey ? errorMetric.metric : "";
  const [selection, setSelection] = useState<{
    scopeKey: string;
    metric: string;
    baselineRunId: string;
    hiddenRunIds: Record<string, boolean>;
  }>({
    scopeKey,
    metric: "",
    baselineRunId: "",
    hiddenRunIds: {},
  });
  const [residualScale, setResidualScale] = useState<"linear" | "log10">("linear");
  const [hoverX, setHoverX] = useState<number | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [manualRefreshTick, setManualRefreshTick] = useState(0);
  const [renderTick, setRenderTick] = useState(0);

  const containerRef = useRef<HTMLDivElement | null>(null);
  const trajCanvasRef = useRef<HTMLCanvasElement | null>(null);
  const resCanvasRef = useRef<HTMLCanvasElement | null>(null);
  const convCanvasRef = useRef<HTMLCanvasElement | null>(null);

  const activeMetric = selection.scopeKey === scopeKey ? selection.metric : "";
  const activeBaselineRunId = selection.scopeKey === scopeKey ? selection.baselineRunId : "";
  const activeHiddenRunIds =
    selection.scopeKey === scopeKey ? selection.hiddenRunIds : EMPTY_HIDDEN_RUN_IDS;
  const comparison = !error && results && results.baseline === activeBaselineRunId &&
    matchesCampaignResult(results.comparison, props.scenarioId, props.campaignId, activeMetric)
    ? results.comparison : null;
  const convergence = !error && results &&
    matchesCampaignResult(results.convergence, props.scenarioId, props.campaignId, selectedErrorMetric)
    ? results.convergence : null;

  // Observe panel resize and document data-theme changes to redraw Canvas 2D charts cleanly.
  useEffect(() => {
    let rafId: number | null = null;
    const scheduleRedraw = () => {
      if (rafId !== null) return;
      rafId = window.requestAnimationFrame(() => {
        rafId = null;
        setRenderTick((n) => n + 1);
      });
    };

    let resizeObserver: ResizeObserver | null = null;
    if (typeof ResizeObserver !== "undefined" && containerRef.current) {
      resizeObserver = new ResizeObserver(() => {
        scheduleRedraw();
      });
      resizeObserver.observe(containerRef.current);
    }

    let themeObserver: MutationObserver | null = null;
    if (typeof MutationObserver !== "undefined") {
      themeObserver = new MutationObserver(() => {
        scheduleRedraw();
      });
      themeObserver.observe(document.documentElement, {
        attributes: true,
        attributeFilter: ["data-theme"],
      });
    }

    return () => {
      if (rafId !== null) {
        window.cancelAnimationFrame(rafId);
      }
      resizeObserver?.disconnect();
      themeObserver?.disconnect();
    };
  }, []);

  useEffect(() => {
    let cancelled = false;
    setLoading(true);

    void Promise.all([
      testlabApi.compareStudyResults(props.scenarioId, {
        campaignId: props.campaignId,
        metric: activeMetric || undefined,
        baselineRunId: activeBaselineRunId || undefined,
      }),
      testlabApi.getStudyConvergence(props.scenarioId, {
        campaignId: props.campaignId,
        metric: selectedErrorMetric || undefined,
      }),
    ])
      .then(([cmp, conv]) => {
        if (cancelled) return;
        if (!matchesCampaignResult(cmp, props.scenarioId, props.campaignId, activeMetric) ||
            !matchesCampaignResult(conv, props.scenarioId, props.campaignId, selectedErrorMetric)) {
          throw new Error("Odpowiedź nie odpowiada wybranej kampanii i metrykom.");
        }
        setHoverX(null);
        setError(null);
        setResults({ comparison: cmp, convergence: conv, baseline: activeBaselineRunId });
      })
      .catch((err) => {
        if (cancelled) return;
        setError(err instanceof Error ? err.message : String(err));
      })
      .finally(() => {
        if (!cancelled) {
          setLoading(false);
        }
      });

    return () => {
      cancelled = true;
    };
  }, [
    props.scenarioId,
    props.campaignId,
    scopeKey,
    activeMetric,
    selectedErrorMetric,
    activeBaselineRunId,
    props.refreshNonce,
    manualRefreshTick,
  ]);

  const visibleChannels = useMemo(
    () => (comparison?.channels ?? []).filter((ch) => !activeHiddenRunIds[ch.run_id]),
    [comparison, activeHiddenRunIds],
  );

  const trajectoryDomain = useMemo(() => {
    if (!comparison) return null;
    let min = Infinity;
    let max = -Infinity;
    for (const ch of visibleChannels) {
      const xs = ch.x_values ?? comparison.x_values;
      const count = Math.min(xs.length, ch.y_values.length);
      if (count === 0) continue;
      min = Math.min(min, xs[0]!);
      max = Math.max(max, xs[count - 1]!);
    }
    return Number.isFinite(min) && Number.isFinite(max) && min < max ? { min, max } : null;
  }, [comparison, visibleChannels]);

  const residualChannels = visibleChannels.filter((ch) =>
    !ch.is_baseline && (ch.x_values ?? comparison?.x_values ?? []).length > 0 && ch.delta_values.length > 0);
  const hasResiduals = residualChannels.length > 0;
  const showResiduals = hasResiduals && (residualScale === "linear" ||
    residualChannels.some((ch) => ch.delta_values.some((delta) => delta !== 0)));
  const constantTolerance = showResiduals && comparison && !comparison.rtol ? comparison.atol : null;
  const isConvergence = subView === "convergence";
  const menu = isConvergence ? results?.convergence : results?.comparison;
  const displayedMetrics = menu?.available_metrics ?? [];
  const displayedMetric = (isConvergence ? selectedErrorMetric : activeMetric) || menu?.metric_key || "";
  const hasLogData = convergence?.series.some((series) => series.points.some((p) => p.error > 0));

  // Draw synchronized Trajectory & Residual Canvas 2D charts
  useEffect(() => {
    if (subView !== "trajectories" || !comparison || !trajectoryDomain) return;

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

      const { min: xMin, max: xMax } = trajectoryDomain;
      const xSpan = Math.max(1e-30, xMax - xMin);

      let yMin = Infinity;
      let yMax = -Infinity;
      const include = (v: number) => {
        if (!Number.isFinite(v)) return;
        yMin = Math.min(v, yMin);
        yMax = Math.max(v, yMax);
      };
      for (const ch of visibleChannels) {
        if ((ch.x_values ?? comparison.x_values).length === 0) continue;
        const vals = mode === "trajectory" ? ch.y_values : ch.delta_values;
        for (const v of vals) include(mode === "residual" && residualScale === "log10" ? Math.log10(Math.abs(v)) : v);
      }
      if (mode === "residual" && constantTolerance && constantTolerance > 0) {
        if (residualScale === "log10") {
          include(Math.log10(constantTolerance));
        } else {
          include(constantTolerance);
          include(-constantTolerance);
        }
      }
      if (!Number.isFinite(yMin)) return;
      if (yMin === yMax) {
        const extent = Math.abs(yMin) * 0.1 || 1;
        yMin -= extent;
        yMax += extent;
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
      if (mode === "residual" && constantTolerance && constantTolerance > 0) {
        if (residualScale === "linear") {
          const yTop = Math.max(pad.top, toY(constantTolerance));
          const yBot = Math.min(pad.top + plotH, toY(-constantTolerance));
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
          const yTol = toY(Math.log10(constantTolerance));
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
        if (activeHiddenRunIds[ch.run_id]) return;
        const xs = ch.x_values ?? comparison.x_values;
        const vals = mode === "trajectory" ? ch.y_values : ch.delta_values;
        if (vals.length === 0) return;
        const color = getSeriesColor(idx, ch.solver_engine);
        ctx.strokeStyle = color;
        ctx.lineWidth = ch.is_baseline ? 2.6 : 1.9;
        if (ch.is_baseline) ctx.setLineDash([6, 3]);
        ctx.fillStyle = color;
        drawSeriesLine(ctx, xs, vals, toX, toY, mode === "residual" && residualScale === "log10");
        ctx.setLineDash([]);
      });

      // Synchronized crosshair
      if (hoverX !== null && hoverX >= xMin && hoverX <= xMax) {
        const px = toX(hoverX);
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
  }, [comparison, constantTolerance, visibleChannels, activeHiddenRunIds, residualScale, hoverX, subView, renderTick, trajectoryDomain]);

  const extConvergence = convergence as ExtendedConvergenceResponse | null;
  const convergenceUseInverse = extConvergence
    ? extConvergence.inverse_param === true
      ? true
      : extConvergence.inverse_param === false
        ? false
        : isInverseSweepParam(extConvergence.sweep_param_name, extConvergence.sweep_param_unit)
    : false;
  const convergenceXAxisLabel = extConvergence
    ? extConvergence.x_axis_label?.trim() ||
      (convergenceUseInverse
        ? `1 / ${extConvergence.sweep_param_name}`
        : `${extConvergence.sweep_param_name}${extConvergence.sweep_param_unit ? ` [${extConvergence.sweep_param_unit}]` : ""}`)
    : "h";

  // Draw Log-Log Convergence Canvas 2D chart
  useEffect(() => {
    if (subView !== "convergence" || !extConvergence || extConvergence.series.length === 0) return;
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

    const pad = { top: 22, right: 24, bottom: 44, left: 70 };
    const plotW = Math.max(40, cssW - pad.left - pad.right);
    const plotH = Math.max(40, cssH - pad.top - pad.bottom);

    ctx.fillStyle = palette.bg;
    ctx.fillRect(0, 0, cssW, cssH);

    const resolvePointX = (pt: ExtendedConvergencePoint): number => {
      if (typeof pt.x_value === "number" && Number.isFinite(pt.x_value) && pt.x_value > 0) {
        return pt.x_value;
      }
      return convergenceUseInverse && pt.param_value > 0 ? 1 / pt.param_value : pt.param_value;
    };

    let xMin = Infinity;
    let xMax = -Infinity;
    let yMin = Infinity;
    let yMax = -Infinity;
    for (const s of extConvergence.series) {
      for (const pt of s.points) {
        const xVal = resolvePointX(pt);
        if (xVal <= 0 || pt.error <= 0) continue;
        const lx = Math.log10(xVal);
        const ly = Math.log10(pt.error);
        xMin = Math.min(xMin, lx - 0.15);
        xMax = Math.max(xMax, lx + 0.15);
        yMin = Math.min(yMin, ly - 0.4);
        yMax = Math.max(yMax, ly + 0.4);
      }
    }
    if (!Number.isFinite(xMin)) return;
    if (extConvergence.threshold && extConvergence.threshold > 0) {
      const bound = Math.log10(extConvergence.threshold);
      yMin = Math.min(yMin, bound - 0.4);
      yMax = Math.max(yMax, bound + 0.4);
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

    // Reference O(h^p) slope dashed guide honoring convergence.target_order_p
    const targetOrder = extConvergence.target_order_p;
    if (targetOrder !== null && Number.isFinite(targetOrder) && targetOrder > 0) {
      const refX0 = xMin + 0.15 * (xMax - xMin);
      const refX1 = xMax - 0.15 * (xMax - xMin);
      const refY1 = yMax - 0.18 * (yMax - yMin);
      let drawX0 = refX0;
      let drawY0 = refY1 - targetOrder * (refX1 - refX0);
      if (drawY0 < yMin) {
        drawY0 = yMin;
        drawX0 = Math.max(refX0, refX1 - (refY1 - yMin) / targetOrder);
      }
      ctx.strokeStyle = palette.axis;
      ctx.setLineDash([4, 4]);
      ctx.beginPath();
      ctx.moveTo(toX(drawX0), toY(drawY0));
      ctx.lineTo(toX(refX1), toY(refY1));
      ctx.stroke();
      ctx.setLineDash([]);
      ctx.fillStyle = palette.text;
      ctx.textAlign = "right";
      ctx.textBaseline = "bottom";
      const orderText =
        targetOrder === 2
          ? "O(h²)"
          : targetOrder === 1
            ? "O(h)"
            : `O(h^${Number.isInteger(targetOrder) ? targetOrder : targetOrder.toFixed(1)})`;
      ctx.fillText(orderText, toX(refX1), toY(refY1) - 6);
    }

    // Threshold line
    if (extConvergence.threshold && extConvergence.threshold > 0) {
      const ty = toY(Math.log10(extConvergence.threshold));
      if (ty >= pad.top && ty <= pad.top + plotH) {
        ctx.strokeStyle = palette.okLine;
        ctx.setLineDash([6, 4]);
        ctx.beginPath();
        ctx.moveTo(pad.left, ty);
        ctx.lineTo(pad.left + plotW, ty);
        ctx.stroke();
        ctx.setLineDash([]);
        ctx.fillStyle = palette.okLine;
        ctx.textAlign = "left";
        ctx.textBaseline = "bottom";
        ctx.fillText(`Próg ≤ ${formatScientific(extConvergence.threshold, 1)}`, pad.left + 8, ty - 4);
      }
    }

    // Plot convergence curves sorted by xVal ascending
    extConvergence.series.forEach((s, idx) => {
      const color = getSeriesColor(idx, s.solver_engine);
      const pts = (s.points as readonly ExtendedConvergencePoint[])
        .map((pt) => {
          const xVal = resolvePointX(pt);
          if (!(xVal > 0) || !(pt.error > 0)) return null;
          return {
            xVal,
            px: toX(Math.log10(xVal)),
            py: toY(Math.log10(pt.error)),
          };
        })
        .filter((p): p is NonNullable<typeof p> => p !== null)
        .sort((a, b) => a.xVal - b.xVal);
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

    // X-axis title
    ctx.fillStyle = palette.text;
    ctx.font = "11px sans-serif";
    ctx.textAlign = "right";
    ctx.textBaseline = "bottom";
    ctx.fillText(convergenceXAxisLabel, pad.left + plotW, cssH - 4);
  }, [extConvergence, convergenceUseInverse, convergenceXAxisLabel, subView, renderTick]);

  const handleCanvasPointerMove = (e: React.PointerEvent<HTMLCanvasElement>) => {
    if (!trajectoryDomain) return;
    const rect = e.currentTarget.getBoundingClientRect();
    const padLeft = 66;
    const padRight = 20;
    const plotW = Math.max(1, rect.width - padLeft - padRight);
    const relX = (e.clientX - rect.left - padLeft) / plotW;
    if (relX < 0 || relX > 1) {
      setHoverX(null);
      return;
    }
    const { min, max } = trajectoryDomain;
    setHoverX(min + relX * (max - min));
  };

  return (
    <div ref={containerRef} className="tl-results-workspace" data-testid="convergence-charts-view">
      {/* Sub-navigation & controls */}
      <div className="tl-surface-card">
        <div className="tl-results-toolbar">
          <div className="tl-subtabs-bar tl-subtabs-bar--inline" role="tablist" aria-label="Widoki wyników i zbieżności">
            <button
              type="button"
              role="tab"
              aria-selected={subView === "trajectories"}
              className="tl-center-tab"
              onClick={() => handleSelectSubView("trajectories")}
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
              onClick={() => handleSelectSubView("convergence")}
              data-testid="results-subtab-convergence"
            >
              <TrendingDown size={13} aria-hidden="true" />
              <span>Zbieżność (Δt / h)</span>
            </button>
          </div>

          <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
            {displayedMetrics.length > 0 ? (
              <label className="tl-inline-control">
                <span>Metryka:</span>
                <select
                  className="tl-select"
                  value={displayedMetric}
                  onChange={(e) => {
                    const metric = e.target.value;
                    if (isConvergence) setErrorMetric({ scopeKey, metric });
                    else setSelection((prev) => ({
                      scopeKey,
                      metric,
                      baselineRunId: prev.scopeKey === scopeKey ? prev.baselineRunId : "",
                      hiddenRunIds: prev.scopeKey === scopeKey ? prev.hiddenRunIds : {},
                    }));
                  }}
                >
                  {!displayedMetrics.includes(displayedMetric) ? (
                    <option value={displayedMetric} disabled>Brak danych dla {displayedMetric}</option>
                  ) : null}
                  {displayedMetrics.map((m) => (
                    <option key={m} value={m}>
                      {m}
                    </option>
                  ))}
                </select>
              </label>
            ) : null}

            {subView === "trajectories" && results && results.comparison.channels.length > 0 ? (
              <>
                <label className="tl-inline-control">
                  <span>Baza porównania</span>
                  <select
                    className="tl-select"
                    value={comparison ? comparison.baseline_run_id ?? "" : activeBaselineRunId}
                    onChange={(e) => {
                      const baselineRunId = e.target.value;
                      setSelection((prev) => ({
                        scopeKey,
                        metric: prev.scopeKey === scopeKey ? prev.metric : "",
                        baselineRunId,
                        hiddenRunIds: prev.scopeKey === scopeKey ? prev.hiddenRunIds : {},
                      }));
                    }}
                  >
                    {!comparison?.baseline_run_id ? (
                      <option value="" disabled>Brak zakwalifikowanej bazy</option>
                    ) : null}
                    {results.comparison.channels.map((ch) => (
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
                  disabled={!hasResiduals}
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
              onClick={() => setManualRefreshTick((n) => n + 1)}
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

      {error ? null : loading && !(isConvergence ? convergence : comparison) ? (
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
                    const hidden = Boolean(activeHiddenRunIds[ch.run_id]);
                    return (
                      <button
                        key={ch.run_id}
                        type="button"
                        className={`tl-series-chip ${hidden ? "tl-series-chip--hidden" : ""}`}
                        onClick={() =>
                          setSelection((prev) => {
                            const cur =
                              prev.scopeKey === scopeKey
                                ? prev
                                : { scopeKey, metric: "", baselineRunId: "", hiddenRunIds: {} };
                            return {
                              ...cur,
                              hiddenRunIds: {
                                ...cur.hiddenRunIds,
                                [ch.run_id]: !cur.hiddenRunIds[ch.run_id],
                              },
                            };
                          })
                        }
                      >
                        <span className="tl-series-dot" style={{ background: color }} />
                        <span>{ch.label}</span>
                        {ch.is_baseline ? <em>(baseline)</em> : null}
                      </button>
                    );
                  })}
                </div>

                {comparison.baseline_run_id === null ? (
                  <p className="tl-surface-card__subtitle" role="status">
                    Brak zakwalifikowanej bazy dla tej metryki. Wybierz przebieg z wiarygodnym pomiarem.
                  </p>
                ) : null}
                {trajectoryDomain ? (
                  <div className="tl-charts-stack">
                    <div>
                      <div className="tl-chart-caption">
                        <strong>
                          Przebieg: <code>{comparison.metric_key}</code> [{comparison.y_unit}]
                        </strong>
                        {hoverX !== null && hoverX >= trajectoryDomain.min && hoverX <= trajectoryDomain.max ? (
                          <span className="tl-mono" style={{ fontSize: 11 }}>
                            {comparison.x_label} = {formatScientific(hoverX, 3)}{" "}
                            {comparison.x_unit}
                            {visibleChannels
                              .slice(0, 4)
                              .map((ch) => {
                                const y = sampleTrajectoryAtX(
                                  ch.x_values ?? comparison.x_values, ch.y_values, hoverX,
                                );
                                return y === undefined ? "" : ` · ${ch.label}: ${formatScientific(y, 4)}`;
                              })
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
                        aria-label={`Przebieg ${comparison.metric_key} [${comparison.y_unit}]`}
                        className="tl-canvas-chart"
                        style={{ height: 220 }}
                        onPointerMove={handleCanvasPointerMove}
                        onPointerLeave={() => setHoverX(null)}
                      />
                    </div>

                    <div>
                      <div className="tl-chart-caption">
                        <strong>
                          Różnica Δ = kandydat − baza ({residualScale === "linear" ? "liniowo" : "log₁₀ |Δ|"})
                        </strong>
                        {showResiduals && comparison.atol !== null ? (
                          <span className="tl-pill tl-pill--mono">
                            Tolerancja {formatScientific(comparison.atol, 2)} {comparison.y_unit}
                            {comparison.rtol ? ` + ${formatScientific(comparison.rtol, 2)} × |wartość odniesienia|` : ""}
                          </span>
                        ) : null}
                        {showResiduals && residualScale === "log10" ? <span>Dokładne zera pominięto na osi logarytmicznej.</span> : null}
                      </div>
                      {showResiduals ? (
                        <canvas
                          ref={resCanvasRef}
                          aria-label={`Różnica ${comparison.metric_key} względem bazy [${comparison.y_unit}]`}
                          className="tl-canvas-chart"
                          style={{ height: 185 }}
                          onPointerMove={handleCanvasPointerMove}
                          onPointerLeave={() => setHoverX(null)}
                        />
                      ) : (
                        <p className="tl-surface-card__subtitle">
                          {hasResiduals ? "Wszystkie różnice wynoszą zero. Wybierz skalę liniową." :
                            "Brak widocznych próbek do porównania z bazą."}
                        </p>
                      )}
                    </div>
                  </div>
                ) : (
                  <p style={{ margin: "6px 0 0", fontSize: 12, color: "var(--fm-text-secondary)" }}>
                    Brak widocznych przebiegów wielopunktowych. Tabela zawiera dostępne pomiary skalarne.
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
                        <th scope="col">Host / GPU / SHA</th>
                        <th scope="col">Max |Δ| (L∞) [{comparison.y_unit}]</th>
                        <th scope="col">L₂ / RMS [{comparison.y_unit}]</th>
                        <th scope="col">Budżet tol.</th>
                        <th scope="col">Czas / Speedup</th>
                        <th scope="col">Peak VRAM</th>
                        <th scope="col">Wierność</th>
                        <th scope="col">Werdykt fizyki próby</th>
                      </tr>
                    </thead>
                    <tbody>
                      {comparison.channels.map((ch, idx) => {
                        const fid = fidelityStatusLabel(ch.fidelity_status);
                        const phys = physicsVerdictLabel(ch.physics_verdict);
                        const gpuSummary = ch.gpu_model || ch.gpu_uuid;
                        const noMetrics = ch.delta_values.length === 0;
                        const isScalar = ch.x_values?.length === 0 && ch.y_values.length === 1;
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
                                  Baza
                                </span>
                              ) : null}
                              {isScalar ? (
                                <div className="tl-mono">
                                  {formatScientific(ch.y_values[0], 4)} {comparison.y_unit}
                                  {!noMetrics ? ` · Δ ${formatScientific(ch.delta_values[0], 4)}` : null}
                                </div>
                              ) : null}
                              {noMetrics ? <div>Brak porównywalnych próbek</div> : null}
                            </td>
                            <td style={{ fontSize: 11, lineHeight: 1.45 }}>
                              <div style={{ display: "flex", flexWrap: "wrap", gap: 4, alignItems: "center" }}>
                                <span className="tl-pill tl-pill--mono" title="Host wykonawczy">
                                  {ch.host_node_id ?? "—"}
                                </span>
                                {ch.commit_sha ? (
                                  <span
                                    className="tl-pill tl-pill--mono"
                                    title={`SHA checkoutu: ${ch.commit_sha}`}
                                  >
                                    {ch.commit_sha.slice(0, 8)}
                                  </span>
                                ) : (
                                  <span className="tl-mono" style={{ color: "var(--fm-text-muted)" }}>
                                    SHA: —
                                  </span>
                                )}
                              </div>
                              {gpuSummary ? (
                                <div style={{ marginTop: 2 }}>
                                  <span>{ch.gpu_model ?? "CUDA GPU"}</span>
                                  {ch.gpu_uuid ? (
                                    <div
                                      className="tl-mono"
                                      style={{ fontSize: 10, color: "var(--fm-text-muted)" }}
                                      title={ch.gpu_uuid}
                                    >
                                      {ch.gpu_uuid}
                                    </div>
                                  ) : null}
                                </div>
                              ) : (
                                <div className="tl-mono" style={{ fontSize: 10, color: "var(--fm-text-muted)", marginTop: 2 }}>
                                  {ch.device === "cpu" ? "CPU" : "GPU bez identyfikatora"}
                                </div>
                              )}
                            </td>
                            <td className="tl-mono">
                              {noMetrics ? "—" : formatScientific(ch.max_abs_error, 3)}
                            </td>
                            <td className="tl-mono">
                              {noMetrics
                                ? "—"
                                : `${formatScientific(ch.l2_error, 2)} / ${formatScientific(ch.rms_error, 2)}`}
                            </td>
                            <td className="tl-mono">
                              {!noMetrics && ch.tolerance_budget_pct !== null
                                ? `${ch.tolerance_budget_pct.toFixed(1)}%`
                                : "—"}
                            </td>
                            <td className="tl-mono">
                              {formatDurationMs(ch.duration_ms)}
                              {!noMetrics && ch.speedup_vs_baseline !== null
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
                Błąd <code>{convergence?.metric_key ?? "—"}</code>{" "}
                {convergence?.unit ? `[${convergence.unit}]` : ""} względem <code>{convergenceXAxisLabel}</code>
              </h4>
              <p className="tl-surface-card__subtitle" style={{ marginTop: 2 }}>
                Rząd p obliczamy z dodatnich median błędu dla kolejnych rozdzielczości w skali log–log.
                Zera pozostają w tabeli.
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
                  <code title={s.series_key}>{s.series_key.slice(0, 8)}</code>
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

          {convergence && convergence.excluded_attempt_count > 0 ? (
            <p className="tl-surface-card__subtitle" role="status">
              Pominięte próby bez porównywalnego pomiaru ({convergence.excluded_attempt_count}).
              Wyniki przekraczające tolerancję pozostają w obliczeniach.
            </p>
          ) : null}
          {convergence && convergence.series.length > 0 ? (
            <>
              {hasLogData ? (
                <canvas
                  ref={convCanvasRef}
                  className="tl-canvas-chart"
                  aria-label={`Błąd ${convergence.metric_key} [${convergence.unit}] względem ${convergenceXAxisLabel}`}
                  style={{ height: 280, marginBottom: 14 }}
                />
              ) : (
                <p className="tl-surface-card__subtitle">Wszystkie zmierzone błędy są równe zero. Brak danych do dopasowania log–log.</p>
              )}
              <div className="tl-table-scroll" tabIndex={0} role="region" aria-label="Tabela punktów zbieżności">
                <table className="tl-table">
                  <thead>
                    <tr>
                      <th scope="col">Solver</th>
                      <th scope="col">{convergence.sweep_param_name} → błąd [{convergence.unit}]</th>
                      <th scope="col">Obserwowany rząd p</th>
                      <th scope="col">Rzędy segmentów</th>
                      <th scope="col">Plateau</th>
                      <th scope="col">Próg na najdrobniejszym kroku</th>
                    </tr>
                  </thead>
                  <tbody>
                    {convergence.series.map((s) => (
                      <tr key={s.series_key}>
                        <td>
                          <strong>{s.label}</strong>
                          <div className="tl-mono" title={s.series_key}>Seria {s.series_key.slice(0, 8)}</div>
                        </td>
                        <td className="tl-mono">
                          {s.points
                            .map((p) => `${p.param_label} → ${formatScientific(p.error, 2)}${p.threshold !== null ? " (próg " + formatScientific(p.threshold, 2) + ")" : ""}`)
                            .join(" · ")}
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
                            <span>{s.segment_orders.length ? "Brak" : "—"}</span>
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
              Brak porównywalnych błędów. Wybierz metrykę z wartością odniesienia i uruchom
              badanie dla kilku kroków czasu lub rozdzielczości siatki.
            </p>
          )}
        </div>
      )}
    </div>
  );
}

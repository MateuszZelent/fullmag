import { Activity, AlertTriangle, CheckCircle2, LineChart, RefreshCw, TrendingDown } from "lucide-react";
import {
  useCallback, useEffect, useId, useMemo, useRef, useState,
  type KeyboardEvent, type PointerEvent, type RefObject,
} from "react";

import type {
  StudyConvergenceResponse,
  StudyResultsComparisonResponse,
} from "@testlab/contracts";
import { testlabApi } from "../api/client";
import {
  convergenceMetricLabel, describeDevice, distinguishSeriesLabels, formatCommitOrRunKey,
} from "../model/resultPresentation";
import { chartPadding, drawChartAxes, prepareChart, seriesColor, tickLabels, useChartRedraw } from "../model/useChartRedraw";
import { useResultRequest } from "../model/useResultRequest";
import {
  drawSeriesLine,
  fidelityStatusLabel,
  formatBytes,
  formatCheckoutGroupBadge,
  formatDurationMs,
  formatScientific,
  isInverseSweepParam,
  matchesCampaignResult,
  physicsVerdictLabel,
  resolveEffectiveRunDevice,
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

type TrajectoryProps = {
  comparison: StudyResultsComparisonResponse;
  visibleChannels: StudyResultsComparisonResponse["channels"];
  domain: { min: number; max: number };
  trajectoryRef: RefObject<HTMLCanvasElement | null>;
  residualRef: RefObject<HTMLCanvasElement | null>;
  logarithmic: boolean;
  showResiduals: boolean;
  hasResiduals: boolean;
};

/** Keep pointer movement independent of the canvas draws and the comparison table. */
function TrajectoryPlots({
  comparison, visibleChannels, domain, trajectoryRef, residualRef, logarithmic, showResiduals, hasResiduals,
}: TrajectoryProps) {
  const [position, setPosition] = useState(500);
  const x = position === 1000 ? domain.max : domain.min + (domain.max - domain.min) * position / 1000;
  const coordinate = `${comparison.x_label} = ${formatScientific(x, 5)} ${comparison.x_unit}`;
  const readings = visibleChannels.flatMap(ch => {
    const xs = ch.x_values ?? comparison.x_values;
    if (!xs.length || !ch.y_values.length) return [];
    const y = sampleTrajectoryAtX(xs, ch.y_values, x);
    const delta = ch.is_baseline ? undefined : sampleTrajectoryAtX(xs, ch.delta_values, x);
    const value = y === undefined ? "poza zakresem" : `${formatScientific(y, 5)} ${comparison.y_unit}`;
    return [{ ch, value, delta }];
  });
  const pointTo = (event: PointerEvent<HTMLCanvasElement>) => {
    const canvas = event.currentTarget;
    const rect = canvas.getBoundingClientRect();
    const plotWidth = canvas.clientWidth - chartPadding.left - chartPadding.right;
    if (plotWidth < 1) return;
    const ratio = (event.clientX - rect.left - canvas.clientLeft - chartPadding.left) / plotWidth;
    setPosition(Math.round(1000 * Math.max(0, Math.min(1, ratio))));
  };
  const plot = (residual: boolean) => (
    <div className="tl-chart-plot">
      <canvas
        ref={residual ? residualRef : trajectoryRef}
        role="img"
        aria-label={`${residual ? "Różnica względem bazy" : "Przebieg"} ${comparison.metric_key} [${comparison.y_unit}]. Użyj suwaka do odczytu wartości.`}
        className="tl-canvas-chart tl-chart-sampled"
        style={{ height: residual ? 206 : 254 }}
        onPointerMove={pointTo}
        onPointerDown={pointTo}
      />
      <div className="tl-chart-guide" aria-hidden="true" style={chartPadding}>
        <span style={{ left: `${position / 10}%` }} />
      </div>
    </div>
  );

  return (
    <div className="tl-charts-stack">
      <div>
        <div className="tl-chart-caption">
          <strong>Przebieg <code>{comparison.metric_key}</code> [{comparison.y_unit}]</strong>
          <span>Ustaw kursor na wykresie lub użyj suwaka.</span>
        </div>
        {plot(false)}
        <label className="tl-chart-range" style={{ marginInline: `${chartPadding.left - 8}px ${chartPadding.right - 8}px` }}>
          <span className="tl-sr-only">Odczytaj próbki na osi {comparison.x_label}</span>
          <input type="range" min={0} max={1000} value={position}
            onChange={event => setPosition(Number(event.target.value))}
            aria-valuetext={[coordinate, ...readings.map(({ ch, value, delta }) =>
              `${ch.label}, ${value}${delta === undefined ? "" : `, różnica ${formatScientific(delta, 5)}`}`)].join(". ")}
          />
        </label>
        <div className="tl-chart-samples">
          <div className="tl-chart-caption">
            <strong className="tl-mono">{coordinate}</strong>
            <span>Interpolacja liniowa między próbkami</span>
          </div>
          <ul>
            {readings.map(({ ch, value, delta }) => (
              <li key={ch.run_id}>
                <span>{ch.label}</span>
                <strong className="tl-mono">{value}</strong>
                {delta !== undefined ? <span className="tl-mono">Δ {formatScientific(delta, 4)}</span> : null}
              </li>
            ))}
          </ul>
        </div>
      </div>
      <div>
        <div className="tl-chart-caption">
          <strong>Δ = kandydat − baza {logarithmic ? "(log₁₀ |Δ|)" : ""}</strong>
          {showResiduals && comparison.atol !== null ? (
            <span>
              Tolerancja {formatScientific(comparison.atol, 3)} {comparison.y_unit}
              {comparison.rtol ? ` + ${formatScientific(comparison.rtol, 3)} × |wartość odniesienia|` : ""}
            </span>
          ) : null}
          {showResiduals && logarithmic ? <span>Na osi logarytmicznej pominięto zera.</span> : null}
        </div>
        {showResiduals ? plot(true) : (
          <p className="tl-surface-card__subtitle">
            {hasResiduals ? "Wszystkie różnice wynoszą zero. Wybierz skalę liniową." :
              "Brak widocznych próbek do porównania z bazą."}
          </p>
        )}
      </div>
    </div>
  );
}

export function ConvergenceChartsView(props: ConvergenceChartsViewProps) {
  return <CampaignResults key={`${props.scenarioId}/${props.campaignId}`} {...props} />;
}

function CampaignResults(props: ConvergenceChartsViewProps) {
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
  const [selectedErrorMetric, setErrorMetric] = useState("");
  const [activeMetric, setMetric] = useState("");
  const [activeBaselineRunId, setBaseline] = useState("");
  const [activeHiddenRunIds, setHiddenRunIds] = useState<Record<string, boolean>>({});
  const [residualScale, setResidualScale] = useState<"linear" | "log10">("linear");
  const [manualRefreshTick, setManualRefreshTick] = useState(0);
  const revision = `${props.refreshNonce ?? 0}/${manualRefreshTick}`;
  const tabId = useId();
  const containerRef = useRef<HTMLDivElement | null>(null);
  const trajCanvasRef = useRef<HTMLCanvasElement | null>(null);
  const resCanvasRef = useRef<HTMLCanvasElement | null>(null);
  const convCanvasRef = useRef<HTMLCanvasElement | null>(null);
  const renderTick = useChartRedraw(containerRef);
  const isConvergence = subView === "convergence";
  const requestComparison = useCallback(async () => {
    const data = await testlabApi.compareStudyResults(props.scenarioId, {
      campaignId: props.campaignId,
      metric: activeMetric || undefined,
      baselineRunId: activeBaselineRunId || undefined,
    });
    if (!matchesCampaignResult(data, props.scenarioId, props.campaignId, activeMetric)) {
      throw new Error("Porównanie nie dotyczy wybranej kampanii i wielkości.");
    }
    return data;
  }, [props.scenarioId, props.campaignId, activeMetric, activeBaselineRunId]);
  const requestConvergence = useCallback(async () => {
    const data = await testlabApi.getStudyConvergence(props.scenarioId, {
      campaignId: props.campaignId, metric: selectedErrorMetric || undefined,
    });
    if (!matchesCampaignResult(data, props.scenarioId, props.campaignId, selectedErrorMetric)) {
      throw new Error("Dane zbieżności nie dotyczą wybranej kampanii i wielkości.");
    }
    return data;
  }, [props.scenarioId, props.campaignId, selectedErrorMetric]);
  const comparisonRequest = useResultRequest(requestComparison, revision, !isConvergence);
  const convergenceRequest = useResultRequest(requestConvergence, revision, isConvergence);
  const comparison = useMemo(() => {
    const data = comparisonRequest.data;
    return data && { ...data, channels: distinguishSeriesLabels(data.channels) };
  }, [comparisonRequest.data]);
  const convergence = convergenceRequest.data;
  const { error, loading, lastSuccess: menu } = isConvergence ? convergenceRequest : comparisonRequest;
  const tabProps = (id: ResultsSubView) => ({
    id: `${tabId}-${id}`,
    tabIndex: subView === id ? 0 : -1,
    "aria-controls": `${tabId}-panel`,
    "aria-selected": subView === id,
    onClick: () => handleSelectSubView(id),
    onKeyDown: (event: KeyboardEvent<HTMLButtonElement>) => {
      if (!["ArrowLeft", "ArrowRight", "Home", "End"].includes(event.key)) return;
      event.preventDefault();
      const next = event.key === "Home" ? "trajectories" : event.key === "End" ? "convergence" :
        id === "convergence" ? "trajectories" : "convergence";
      handleSelectSubView(next);
      document.getElementById(`${tabId}-${next}`)?.focus();
    },
  });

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

  const residualChannels = useMemo(() => visibleChannels.filter(ch =>
    !ch.is_baseline && (ch.x_values ?? comparison?.x_values ?? []).length > 0 && ch.delta_values.length > 0),
    [visibleChannels, comparison]);
  const hasResiduals = residualChannels.length > 0;
  const showResiduals = hasResiduals && (residualScale === "linear" ||
    residualChannels.some(ch => ch.delta_values.some(delta => delta !== 0)));
  const constantTolerance = showResiduals && comparison && !comparison.rtol ? comparison.atol : null;
  const displayedMetrics = menu?.available_metrics ?? [];
  const displayedMetric = (isConvergence ? selectedErrorMetric : activeMetric) || menu?.metric_key || "";
  const hasLogData = convergence?.series.some(series => series.points.some(p => p.error > 0));

  // Draw synchronized Trajectory & Residual Canvas 2D charts
  useEffect(() => {
    if (subView !== "trajectories" || !comparison || !trajectoryDomain) return;

    const drawLineChart = (
      canvas: HTMLCanvasElement | null,
      mode: "trajectory" | "residual",
    ) => {
      if (!canvas) return;
      const board = prepareChart(canvas);
      if (!board) return;
      const { ctx, styles, palette, pad, plotW, plotH } = board;
      const { min: xMin, max: xMax } = trajectoryDomain;
      const xSpan = xMax - xMin;

      let yMin = Infinity;
      let yMax = -Infinity;
      const include = (v: number) => {
        if (!Number.isFinite(v)) return;
        yMin = Math.min(v, yMin);
        yMax = Math.max(v, yMax);
      };
      for (const ch of mode === "trajectory" ? visibleChannels : residualChannels) {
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

      drawChartAxes(board, tickLabels(xMin, xMax),
        tickLabels(yMin, yMax, mode === "residual" && residualScale === "log10"),
        `${comparison.x_label} [${comparison.x_unit}]`,
      );

      // Tolerance band on residual chart
      if (mode === "residual" && constantTolerance && constantTolerance > 0) {
        if (residualScale === "linear") {
          const yTop = Math.max(pad.top, toY(constantTolerance));
          const yBot = Math.min(pad.top + plotH, toY(-constantTolerance));
          ctx.save();
          ctx.globalAlpha = 0.12;
          ctx.fillStyle = palette.okLine;
          ctx.fillRect(pad.left, yTop, plotW, Math.max(2, yBot - yTop));
          ctx.restore();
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
        if (activeHiddenRunIds[ch.run_id] || (mode === "residual" && ch.is_baseline)) return;
        const xs = ch.x_values ?? comparison.x_values;
        const vals = mode === "trajectory" ? ch.y_values : ch.delta_values;
        if (!xs.length || !vals.length) return;
        const color = seriesColor(idx, ch.solver_engine, styles);
        ctx.strokeStyle = color;
        ctx.lineWidth = ch.is_baseline ? 2.6 : 1.9;
        if (ch.is_baseline) ctx.setLineDash([6, 3]);
        ctx.fillStyle = color;
        drawSeriesLine(ctx, xs, vals, toX, toY, mode === "residual" && residualScale === "log10");
        ctx.setLineDash([]);
      });
    };

    drawLineChart(trajCanvasRef.current, "trajectory");
    drawLineChart(resCanvasRef.current, "residual");
  }, [comparison, constantTolerance, visibleChannels, residualChannels, activeHiddenRunIds,
    residualScale, subView, renderTick, trajectoryDomain]);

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
    const board = prepareChart(canvas);
    if (!board) return;
    const { ctx, styles, palette, pad, plotW, plotH } = board;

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

    drawChartAxes(board, tickLabels(xMin, xMax, true), tickLabels(yMin, yMax, true), convergenceXAxisLabel);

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
        ctx.fillText(`Próg ≤ ${formatScientific(extConvergence.threshold, 2)}`, pad.left + 8, ty - 4, plotW - 8);
      }
    }

    // Plot convergence curves sorted by xVal ascending
    extConvergence.series.forEach((s, idx) => {
      const color = seriesColor(idx, s.solver_engine, styles);
      const points = (s.points as readonly ExtendedConvergencePoint[])
        .map(pt => ({ x: resolvePointX(pt), error: pt.error }))
        .sort((a, b) => a.x - b.x);
      const pts: { px: number; py: number }[] = [];
      ctx.strokeStyle = color;
      ctx.fillStyle = color;
      ctx.lineWidth = 2.2;
      ctx.beginPath();
      let connected = false;
      for (const point of points) {
        if (!(point.x > 0) || !(point.error > 0)) {
          connected = false;
          continue;
        }
        const px = toX(Math.log10(point.x));
        const py = toY(Math.log10(point.error));
        if (connected) ctx.lineTo(px, py);
        else ctx.moveTo(px, py);
        connected = true;
        pts.push({ px, py });
      }
      ctx.stroke();
      for (const p of pts) {
        ctx.beginPath();
        ctx.arc(p.px, p.py, 4.5, 0, Math.PI * 2);
        ctx.fill();
      }
    });
  }, [extConvergence, convergenceUseInverse, convergenceXAxisLabel, subView, renderTick]);

  return (
    <div ref={containerRef} className="tl-results-stack tl-results-workspace" data-testid="convergence-charts-view">
      {/* Sub-navigation & controls */}
      <div className="tl-surface-card">
        <div className="tl-results-toolbar">
          <div className="tl-subtabs-bar tl-subtabs-bar--inline" role="tablist" aria-label="Widoki wyników i zbieżności">
            <button
              type="button"
              role="tab"
              {...tabProps("trajectories")}
              className="tl-center-tab"
              data-testid="results-subtab-trajectories"
            >
              <LineChart size={13} aria-hidden="true" />
              <span>Przebiegi i różnice</span>
            </button>
            <button
              type="button"
              role="tab"
              {...tabProps("convergence")}
              className="tl-center-tab"
              data-testid="results-subtab-convergence"
            >
              <TrendingDown size={13} aria-hidden="true" />
              <span>Zbieżność (Δt / h)</span>
            </button>
          </div>

          <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
            {displayedMetrics.length > 0 ? (
              <label className="tl-inline-control">
                <span>Wielkość</span>
                <select
                  className="tl-select"
                  value={displayedMetric}
                  onChange={event => {
                    if (isConvergence) setErrorMetric(event.target.value);
                    else setMetric(event.target.value);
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

            {!isConvergence && comparisonRequest.lastSuccess?.channels.length ? (
              <>
                <label className="tl-inline-control">
                  <span>Baza porównania</span>
                  <select
                    className="tl-select"
                    value={activeBaselineRunId}
                    onChange={event => setBaseline(event.target.value)}
                  >
                    <option value="">Automatyczna</option>
                    {comparisonRequest.lastSuccess.channels.map(ch => (
                      <option key={ch.run_id} value={ch.run_id}>
                        {ch.label} ({formatCommitOrRunKey(`run:${ch.run_id}`)})
                      </option>
                    ))}
                  </select>
                </label>

                <button
                  type="button"
                  className="fm-button fm-button--secondary"
                  disabled={!hasResiduals}
                  aria-pressed={residualScale === "log10"}
                  onClick={() => setResidualScale(prev => prev === "linear" ? "log10" : "linear")}
                >
                  Skala logarytmiczna |Δ|
                </button>
              </>
            ) : null}

            <button
              type="button"
              className="fm-button fm-button--secondary"
              aria-label="Odśwież wyniki"
              disabled={loading}
              onClick={() => setManualRefreshTick(n => n + 1)}
            >
              <RefreshCw size={14} className={loading ? "tl-spin" : undefined} aria-hidden="true" />
            </button>
          </div>
        </div>

      </div>
      <div role="tabpanel" className="tl-result-panel" tabIndex={0} id={`${tabId}-panel`}
        aria-labelledby={`${tabId}-${subView}`} aria-busy={loading}>
      {error ? (
        <div className="tl-results-notice" role="alert">
          <span>{error}</span>
          <button type="button" className="fm-button fm-button--secondary" onClick={() => setManualRefreshTick(n => n + 1)}>
            Spróbuj ponownie
          </button>
        </div>
      ) : loading && !(isConvergence ? convergence : comparison) ? (
        <div className="tl-surface-card" role="status">
          {isConvergence ? "Wczytywanie danych zbieżności…" : "Wczytywanie przebiegów…"}
        </div>
      ) : subView === "trajectories" ? (
        <>
          {comparison && comparison.channels.length > 0 ? (
            <>
              {/* Legend & series toggles */}
              <div className="tl-surface-card">
                <div className="tl-results-legend" role="group" aria-label="Widoczność serii na wykresie">
                  {comparison.channels.map((ch, idx) => {
                    const hidden = Boolean(activeHiddenRunIds[ch.run_id]);
                    const plotted = (ch.x_values ?? comparison.x_values).length > 0 && ch.y_values.length > 0;
                    const label = (
                      <>
                        <span className="tl-series-dot" style={{ background: seriesColor(idx, ch.solver_engine) }} />
                        <span>{ch.label}</span>
                        {ch.is_baseline ? <strong>Baza</strong> : null}
                      </>
                    );
                    return plotted ? (
                      <button
                        key={ch.run_id}
                        type="button"
                        title={ch.run_id}
                        aria-pressed={!hidden}
                        className={`tl-series-chip ${hidden ? "tl-series-chip--hidden" : ""}`}
                        onClick={() => setHiddenRunIds(prev => ({ ...prev, [ch.run_id]: !prev[ch.run_id] }))}
                      >
                        {label}
                      </button>
                    ) : (
                      <span key={ch.run_id} title={ch.run_id} className="tl-series-chip">{label}</span>
                    );
                  })}
                </div>

                {comparison.baseline_run_id === null ? (
                  <p className="tl-surface-card__subtitle" role="status">
                    Nie ma potwierdzonej bazy dla tej wielkości. Wybierz przebieg z wiarygodnym pomiarem.
                  </p>
                ) : comparison.channels.some(ch => ch.comparison_issue === "sweep_mismatch") ? (
                  <p className="tl-surface-card__subtitle" role="status">
                    Dla innych punktów przemiatania widać tylko pomiary. Aby porównać wyniki,
                    wybierz bazę z tym samym parametrem, jednostką i wartością.
                  </p>
                ) : null}
                {trajectoryDomain ? (
                  <TrajectoryPlots
                    comparison={comparison}
                    visibleChannels={visibleChannels}
                    domain={trajectoryDomain}
                    trajectoryRef={trajCanvasRef}
                    residualRef={resCanvasRef}
                    logarithmic={residualScale === "log10"}
                    hasResiduals={hasResiduals}
                    showResiduals={showResiduals}
                  />
                ) : (
                  <p className="tl-surface-card__subtitle">
                    {comparison.channels.some(ch => (ch.x_values ?? comparison.x_values).length > 1)
                      ? "Włącz wybraną serię w legendzie, aby zobaczyć przebieg."
                      : "Brak przebiegów wielopunktowych. Dostępne pomiary są w tabeli."}
                  </p>
                )}
              </div>

              {/* Cross-solver KPI table */}
              <div className="tl-surface-card">
                <h4 style={{ margin: "0 0 10px", fontSize: 13.5, fontWeight: 600 }}>
                  Porównanie solverów ({comparison.channels.length})
                </h4>
                <p className="tl-surface-card__subtitle">
                  Porównanie i Δ dotyczą wybranej wielkości względem bazy. Werdykt fizyki obejmuje całą próbę.
                </p>
                <div className="tl-table-scroll" tabIndex={0} role="region" aria-label="Tabela porównania solverów">
                  <table className="tl-table">
                    <thead>
                      <tr>
                        <th scope="col">Wariant</th>
                        <th scope="col">Urządzenie i rewizja</th>
                        <th scope="col">Porównanie</th>
                        <th scope="col">Max |Δ| (L∞) [{comparison.y_unit}]</th>
                        <th scope="col">L₂ / RMS [{comparison.y_unit}]</th>
                        <th scope="col">Zużycie tolerancji</th>
                        <th scope="col">Czas i przyspieszenie</th>
                        <th scope="col">Maks. VRAM</th>
                        <th scope="col">Wierność</th>
                        <th scope="col">Werdykt fizyki</th>
                      </tr>
                    </thead>
                    <tbody>
                      {comparison.channels.map((ch, idx) => {
                        const fid = fidelityStatusLabel(ch.fidelity_status);
                        const phys = physicsVerdictLabel(ch.physics_verdict);
                        const hasGpuHint =
                          ch.requested_device != null ||
                          (ch.vram_peak_bytes ?? 0) > 0 ||
                          Boolean(ch.gpu_model || ch.gpu_uuid);
                        const resolvedRunDevice =
                          ch.device != null
                            ? { device: ch.device, gpuLabel: ch.gpu_model ?? null }
                            : hasGpuHint
                              ? resolveEffectiveRunDevice(
                                  {
                                    device: ch.device,
                                    requested_solver_spec: ch.requested_device
                                      ? { device: ch.requested_device }
                                      : null,
                                    resolved_solver_spec: ch.gpu_model
                                      ? { gpu_model: ch.gpu_model }
                                      : null,
                                    confirmed_gpu_model: ch.gpu_model,
                                    confirmed_gpu_uuid: ch.gpu_uuid,
                                  },
                                  {
                                    telemetry: { vram_peak_bytes: ch.vram_peak_bytes },
                                    confirmed_gpu_model: ch.gpu_model,
                                    confirmed_gpu_uuid: ch.gpu_uuid,
                                  },
                                )
                              : { device: null, gpuLabel: ch.gpu_model ?? null };
                        const device = describeDevice(
                          resolvedRunDevice.device,
                          ch.requested_device,
                          resolvedRunDevice.gpuLabel,
                        );
                        const noMetrics = ch.delta_values.length === 0;
                        const isScalar = ch.y_values.length === 1;
                        const precision = ch.precision === "single" ? "FP32" : ch.precision === "double" ? "FP64" : null;
                        return (
                          <tr key={ch.run_id}>
                            <td>
                              <span
                                className="tl-series-dot"
                                style={{
                                  background: seriesColor(idx, ch.solver_engine),
                                  display: "inline-block",
                                  marginRight: 6,
                                }}
                              />
                              <strong title={ch.run_id}>{ch.label}</strong>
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
                              {noMetrics && !ch.comparison_issue ? <div>Brak porównywalnych próbek</div> : null}
                            </td>
                            <td className="tl-result-hardware">
                              <strong>{device.label}{precision ? ` · ${precision}` : ""}</strong>
                              {device.intent ? <div className="tl-result-intent">{device.intent}</div> : null}
                              {ch.requested_precision && ch.requested_precision !== ch.precision ? (
                                <div className="tl-result-intent">
                                  Żądano {ch.requested_precision === "single" ? "FP32" : "FP64"}
                                </div>
                              ) : null}
                              <div className="tl-result-detail">
                                {ch.host_node_id ?? "Nieznany węzeł"}{" "}
                                <code title={ch.commit_sha ?? undefined}>{formatCheckoutGroupBadge(ch.commit_sha) !== "—" ? formatCheckoutGroupBadge(ch.commit_sha) : formatCommitOrRunKey(ch.commit_sha)}</code>
                              </div>
                              {ch.gpu_uuid && resolvedRunDevice.device !== "cpu" ? (
                                <code className="tl-result-detail">{ch.gpu_uuid}</code>
                              ) : null}
                            </td>
                            <td>
                              {ch.is_baseline ? "Baza" : ch.comparison_issue === "sweep_mismatch" ? (
                                <span>Inny punkt przemiatania</span>
                              ) : noMetrics || ch.passed === null ? "Bez oceny" : (
                                <span className={`tl-pill tl-pill--${ch.passed ? "ok" : "danger"}`}>
                                  {ch.passed ? "Zgodność" : "Poza tolerancją"}
                                </span>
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
                Brak ukończonych prób do porównania. Sprawdź zakładkę <strong>Graf i postęp kampanii</strong>.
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
                <span title={convergence?.metric_key}>{convergenceMetricLabel(convergence?.metric_key)}</span>{" "}
                {convergence?.unit ? `[${convergence.unit}]` : ""} względem <code>{convergenceXAxisLabel}</code>
              </h4>
              <p className="tl-surface-card__subtitle" style={{ marginTop: 2 }}>
                Rząd p obliczamy z dodatnich median błędu dla kolejnych rozdzielczości w skali log–log.
                Zera pozostają w tabeli.
              </p>
            </div>
            <div className="tl-results-legend">
              {(convergence?.series ?? []).map((s, idx) => (
                <span key={s.series_key} className="tl-series-chip">
                  <span
                    className="tl-series-dot"
                    style={{ background: seriesColor(idx, s.solver_engine) }}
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
                  role="img"
                  aria-label={`${convergenceMetricLabel(convergence.metric_key)} [${convergence.unit}] względem ${convergenceXAxisLabel}. Punkty i rzędy podano w tabeli.`}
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
                          <ul className="tl-result-series">
                            {s.points.map(p => (
                              <li key={p.run_id}>
                                {p.param_label} → {formatScientific(p.error, 3)}
                                {p.threshold !== null ? ` (próg ${formatScientific(p.threshold, 3)})` : ""}
                              </li>
                            ))}
                          </ul>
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
                              <CheckCircle2 size={11} aria-hidden="true" /> Zaliczony
                            </span>
                          ) : s.finest_passed === false ? (
                            <span className="tl-pill tl-pill--danger">Niezaliczony</span>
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
              Brak porównywalnych błędów. Wybierz wielkość z wartością odniesienia i uruchom
              badanie dla kilku kroków czasu lub rozdzielczości siatki.
            </p>
          )}
        </div>
      )}
      </div>
    </div>
  );
}

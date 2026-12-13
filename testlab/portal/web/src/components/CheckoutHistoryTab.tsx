import {
  ChevronDown,
  ChevronRight,
  ExternalLink,
  GitCommitHorizontal,
  Play,
  RefreshCw,
} from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";

import type {
  CheckoutTrendPoint,
  StudyCheckoutTrendsResponse,
} from "@testlab/contracts";
import { usePortalReadOnly } from "../hooks/usePortalReadOnly";
import { testlabApi } from "../api/client";
import {
  formatBytes,
  formatCheckoutGroupBadge,
  formatDurationMs,
  formatScientific,
  trendControlState,
} from "../model/v3Helpers";
import { verdictLabelPl } from "../model/v2Helpers";
import { comparisonPair } from "../model/resultPresentation";
import { chartPadding, drawChartAxes, prepareChart, seriesColor, tickLabels, useChartRedraw } from "../model/useChartRedraw";

export interface CheckoutHistoryTabProps {
  readonly scenarioId: string;
  readonly refreshNonce?: number;
  readonly onOpenRun: (labRunId: string) => void;
  readonly onRerunCampaignOnCommit: (commitSha: string) => void;
}

export function CheckoutHistoryTab(props: CheckoutHistoryTabProps) {
  return <RevisionTrends key={props.scenarioId} {...props} />;
}

function RevisionTrends(props: CheckoutHistoryTabProps) {
  const readOnly = usePortalReadOnly();
  const [previous, setTrends] = useState<StudyCheckoutTrendsResponse | null>(null);
  const [filters, setFilters] = useState({ metric: "", gpuUuid: "" });
  const [error, setError] = useState<string | null>(null);
  const { data: response, metrics, metric, gpus, missingGpu } = trendControlState(
    previous, props.scenarioId, filters, error,
  );
  const [selectedUnit, setSelectedUnit] = useState("");
  const units = useMemo(() => Array.from(new Set(response?.series.map((s) => s.unit))), [response]);
  const unit = units.includes(selectedUnit) ? selectedUnit : units[0] ?? "";
  const trends = useMemo(() => response && ({
    ...response, unit, series: response.series.filter((s) => s.unit === unit),
  }), [response, unit]);
  const comparable = useMemo(() => trends?.series.filter((s) => s.comparable) ?? [], [trends]);
  const [commitSelection, setCommitSelection] = useState({ a: "", b: "" });
  const [expandedKey, setExpandedKey] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [manualRefreshTick, setManualRefreshTick] = useState(0);
  const containerRef = useRef<HTMLDivElement | null>(null);
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const renderTick = useChartRedraw(containerRef);

  useEffect(() => {
    let cancelled = false;
    setLoading(true);
    setError(null);

    void testlabApi
      .getStudyCheckoutTrends(props.scenarioId, {
        metric: filters.metric || undefined,
        limitCommits: 30,
        gpuUuid: filters.gpuUuid || undefined,
      })
      .then((data) => {
        if (cancelled) return;
        if (!trendControlState(data, props.scenarioId, filters, null).data) {
          throw new Error("Odpowiedź nie odpowiada wybranym filtrom historii.");
        }
        setError(null);
        setTrends(data);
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
  }, [props.scenarioId, filters, props.refreshNonce, manualRefreshTick]);

  const orderedCommits = useMemo(() => {
    const seen = new Map<string, { sha: string; shortSha: string; refLabel: string | null; date: string }>();
    for (const series of comparable) {
      for (const point of series.points) {
        const sha = point.commit_sha;
        const date = point.commit_date ?? point.runs[0]?.created_at ?? "";
        const existing = seen.get(sha);
        if (!existing || date < existing.date) {
          seen.set(sha, { sha, shortSha: formatCheckoutGroupBadge(sha), refLabel: point.ref_label, date });
        }
      }
    }
    return [...seen.values()].sort((a, b) => a.date.localeCompare(b.date) || a.sha.localeCompare(b.sha));
  }, [comparable]);

  const [commitA, commitB] = comparisonPair(orderedCommits.map(c => c.sha), commitSelection.a, commitSelection.b);
  const selectB = (value: string) => setCommitSelection({ a: value === commitA ? commitB : commitA, b: value });
  const candidateIndex = orderedCommits.findIndex(c => c.sha === commitB);
  const commonBounds = useMemo(() => {
    const first = comparable[0];
    if (!first || first.threshold === null || first.expected_value === null || !comparable.every(
      (s) => s.threshold === first.threshold && s.expected_value === first.expected_value,
    )) return [];
    return [first.expected_value - first.threshold, first.expected_value + first.threshold];
  }, [comparable]);

  // Draw Multi-Solver Canvas 2D Trend Chart with min-max dispersion bars
  useEffect(() => {
    if (!trends || orderedCommits.length === 0) return;
    const canvas = canvasRef.current;
    if (!canvas) return;

    const board = prepareChart(canvas, false);
    if (!board) return;
    const { ctx, styles, palette, pad, plotW, plotH } = board;

    let yMin = Infinity;
    let yMax = -Infinity;
    for (const s of comparable) {
      for (const p of s.points) {
        yMin = Math.min(yMin, p.min_value);
        yMax = Math.max(yMax, p.max_value);
      }
    }
    for (const bound of commonBounds) {
      yMin = Math.min(yMin, bound);
      yMax = Math.max(yMax, bound);
    }
    if (yMin === yMax) {
      const padY = Math.abs(yMin) * 0.1 || 1;
      yMin -= padY;
      yMax += padY;
    }
    const margin = (yMax - yMin) * 0.14;
    yMin -= margin;
    yMax += margin;

    const commitIndex = new Map(orderedCommits.map((c, i) => [c.sha, i]));
    const toX = (idx: number) =>
      orderedCommits.length === 1
        ? pad.left + plotW / 2
        : pad.left + (idx / (orderedCommits.length - 1)) * plotW;
    const toY = (v: number) => pad.top + (1 - (v - yMin) / (yMax - yMin)) * plotH;

    drawChartAxes(board, orderedCommits.map(c => c.shortSha), tickLabels(yMin, yMax));

    // These are raw values, so draw limits around the pinned reference value.
    for (const bound of commonBounds) {
      const ty = toY(bound);
      if (ty >= pad.top && ty <= pad.top + plotH) {
        ctx.strokeStyle = palette.okLine;
        ctx.setLineDash([5, 4]);
        ctx.beginPath();
        ctx.moveTo(pad.left, ty);
        ctx.lineTo(pad.left + plotW, ty);
        ctx.stroke();
        ctx.setLineDash([]);
      }
    }

    // Series polylines + min/max error bars
    comparable.forEach((s, sIdx) => {
      const color = seriesColor(sIdx, s.solver_engine, styles);
      const pts = s.points
        .map((p) => {
          const ci = commitIndex.get(p.commit_sha);
          if (ci === undefined) return null;
          return {
            x: toX(ci),
            yMed: toY(p.median_value),
            yMin: toY(p.min_value),
            yMax: toY(p.max_value),
            count: p.run_count,
          };
        })
        .filter((x): x is NonNullable<typeof x> => x !== null)
        .sort((a, b) => a.x - b.x);
      ctx.strokeStyle = color;
      ctx.fillStyle = color;
      ctx.lineWidth = 2.1;
      ctx.beginPath();
      pts.forEach((pt, idx) => {
        if (idx === 0) ctx.moveTo(pt.x, pt.yMed);
        else ctx.lineTo(pt.x, pt.yMed);
      });
      ctx.stroke();

      for (const pt of pts) {
        if (pt.count > 1) {
          ctx.lineWidth = 1.4;
          ctx.beginPath();
          ctx.moveTo(pt.x, pt.yMin);
          ctx.lineTo(pt.x, pt.yMax);
          ctx.moveTo(pt.x - 4, pt.yMin);
          ctx.lineTo(pt.x + 4, pt.yMin);
          ctx.moveTo(pt.x - 4, pt.yMax);
          ctx.lineTo(pt.x + 4, pt.yMax);
          ctx.stroke();
        }
        ctx.beginPath();
        ctx.arc(pt.x, pt.yMed, 4.5, 0, Math.PI * 2);
        ctx.fill();
      }
    });
  }, [trends, comparable, commonBounds, orderedCommits, renderTick]);

  // Compute A vs B comparison rows per solver
  const abRows = useMemo(() => {
    if (!commitA || !commitB || commitA === commitB) return [];
    return comparable.flatMap((s) => {
      const ptA: CheckoutTrendPoint | undefined = s.points.find((p) => p.commit_sha === commitA);
      const ptB: CheckoutTrendPoint | undefined = s.points.find((p) => p.commit_sha === commitB);
      if (!ptA || !ptB) return [];
      return [{
        seriesKey: s.series_key, label: s.label, ptA, ptB,
        delta: ptB.median_value - ptA.median_value,
      }];
    });
  }, [comparable, commitA, commitB]);

  return (
    <div ref={containerRef} className="tl-results-stack tl-trends-workspace" data-testid="checkout-history-tab">
      <div className="tl-surface-card">
        <div className="tl-results-toolbar">
          <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
            <GitCommitHorizontal size={16} style={{ color: "var(--fm-accent-text)" }} aria-hidden="true" />
            <h3 style={{ margin: 0, fontSize: 14, fontWeight: 600 }}>
              Porównanie rewizji A i B
            </h3>
          </div>
          <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
            {gpus.length > 0 || missingGpu ? (
              <label className="tl-inline-control">
                <span>GPU</span>
                <select
                  className="tl-select tl-input--mono"
                  value={filters.gpuUuid}
                  onChange={(e) => setFilters({ metric, gpuUuid: e.target.value })}
                  data-testid="trends-gpu-filter"
                >
                  <option value="">Wszystkie urządzenia</option>
                  {missingGpu ? <option value={filters.gpuUuid} disabled>{filters.gpuUuid} (brak danych)</option> : null}
                  {gpus.map((g) => (
                    <option key={g.gpu_uuid} value={g.gpu_uuid}>
                      {g.gpu_model ?? "GPU"} ({g.gpu_uuid})
                    </option>
                  ))}
                </select>
              </label>
            ) : null}
            {units.length > 1 ? (
              <label className="tl-inline-control">
                <span>Jednostka</span>
                <select className="tl-select" value={unit} onChange={(e) => setSelectedUnit(e.target.value)}>
                  {units.map((u) => <option key={u} value={u}>{u}</option>)}
                </select>
              </label>
            ) : null}
            {metrics.length > 0 ? (
              <label className="tl-inline-control">
                <span>Wielkość</span>
                <select
                  className="tl-select"
                  value={metric}
                  onChange={(e) => {
                    setFilters({ metric: e.target.value, gpuUuid: "" });
                    setSelectedUnit("");
                  }}
                >
                  {!metrics.includes(metric) ? <option value={metric} disabled>{metric} (brak danych)</option> : null}
                  {metrics.map((m) => (
                    <option key={m} value={m}>
                      {m}
                    </option>
                  ))}
                </select>
              </label>
            ) : null}
            <button
              type="button"
              className="fm-button fm-button--secondary"
              style={{ fontSize: 11.5, paddingInline: 9 }}
              aria-label="Odśwież historię rewizji"
              disabled={loading}
              onClick={() => setManualRefreshTick((n) => n + 1)}
            >
              <RefreshCw size={14} className={loading ? "tl-spin" : undefined} aria-hidden="true" />
            </button>
          </div>
        </div>

        {error ? (
          <div className="tl-alert tl-alert--danger" role="alert" style={{ marginTop: 10 }}>
            {error}
            <button type="button" className="fm-button fm-button--secondary" onClick={() => setManualRefreshTick(n => n + 1)}>
              Spróbuj ponownie
            </button>
          </div>
        ) : null}

        {trends && trends.excluded_attempt_count > 0 ? (
          <p className="tl-surface-card__subtitle" role="status">
            Pominięte próby z niepełnym wykonaniem lub niezgodnym eksperymentem ({trends.excluded_attempt_count}).
          </p>
        ) : null}

        {error ? null : loading && !trends ? (
          <p style={{ margin: "12px 0 0", fontSize: 13, color: "var(--fm-text-muted)" }}>
            Wczytywanie historii rewizji…
          </p>
        ) : trends && trends.series.length > 0 ? (
          <>
            <div className="tl-results-legend">
              {comparable.map((s, idx) => (
                <span key={s.series_key} className="tl-series-chip" title={s.effective_script_sha256 ?? s.version_id}>
                  <span
                    className="tl-series-dot"
                    style={{ background: seriesColor(idx, s.solver_engine) }}
                  />
                  <span>{s.label}</span>
                  <code>{s.series_key.slice(0, 8)}</code>
                  <span className="tl-mono" style={{ color: "var(--fm-text-muted)" }}>
                    ({s.points.length} pkt)
                  </span>
                </span>
              ))}
            </div>

            {comparable.length > 0 ? (
              <>
                <p className="tl-surface-card__subtitle">
                  Mediana {trends.metric_key} [{trends.unit}] z zakresem min–max powtórzeń.
                  {commonBounds.length === 2 ? ` Granice akceptacji [${formatScientific(commonBounds[0])}, ${formatScientific(commonBounds[1])}].` : ""}
                </p>
                <div className="tl-chart-plot">
                  <canvas
                    ref={canvasRef}
                    role="img"
                    className="tl-canvas-chart"
                    aria-label={`Mediana ${trends.metric_key} [${trends.unit}] według rewizji. Dane i zakres powtórzeń w tabeli poniżej.`}
                    style={{ height: 250 }}
                  />
                  {orderedCommits.length > 1 ? (
                    <div className="tl-chart-guide" aria-hidden="true" style={{
                      left: chartPadding.left, right: chartPadding.right, top: chartPadding.top, bottom: 32,
                    }}>
                      <span style={{ left: `${100 * candidateIndex / (orderedCommits.length - 1)}%` }} />
                    </div>
                  ) : null}
                </div>
                {orderedCommits.length > 1 ? (
                  <label className="tl-chart-range" style={{ marginInline: `${chartPadding.left - 8}px ${chartPadding.right - 8}px` }}>
                    <span className="tl-sr-only">Wybierz rewizję B na wykresie</span>
                    <input type="range" min={0} max={orderedCommits.length - 1} value={candidateIndex}
                      aria-valuetext={formatCheckoutGroupBadge(commitB)}
                      onChange={e => selectB(orderedCommits[Number(e.target.value)]!.sha)} />
                  </label>
                ) : null}
              </>
            ) : null}
            {trends.series.length > comparable.length ? (
              <p className="tl-surface-card__subtitle">
                Próby bez pełnego potwierdzenia konfiguracji lub z lokalnymi zmianami pokazano osobno w tabeli.
              </p>
            ) : null}

            {/* Base A vs Candidate B Comparison Bar */}
            {orderedCommits.length >= 1 ? (
              <div className="tl-ab-bar">
                <label className="tl-inline-control">
                  <span>Baza A</span>
                  <select
                    className="tl-select tl-input--mono"
                    value={commitA}
                    title={commitA}
                    disabled={orderedCommits.length < 2}
                    onChange={e => setCommitSelection({
                      a: e.target.value, b: e.target.value === commitB ? commitA : commitB,
                    })}
                  >
                    {orderedCommits.length < 2 ? <option value="">Brak drugiej rewizji</option> : null}
                    {orderedCommits.map((c) => (
                      <option key={c.sha} value={c.sha}>
                        {c.shortSha} {c.refLabel ? `(${c.refLabel})` : ""}
                      </option>
                    ))}
                  </select>
                </label>

                <label className="tl-inline-control">
                  <span>Kandydat B</span>
                  <select
                    className="tl-select tl-input--mono"
                    value={commitB}
                    title={commitB}
                    onChange={e => selectB(e.target.value)}
                  >
                    {orderedCommits.map((c) => (
                      <option key={c.sha} value={c.sha}>
                        {c.shortSha} {c.refLabel ? `(${c.refLabel})` : ""}
                      </option>
                    ))}
                  </select>
                </label>

                {!readOnly && /^[a-f0-9]{40}$/i.test(commitB) ? (
                  <button
                    type="button"
                    className="fm-button fm-button--primary"
                    style={{ fontSize: 12, paddingInline: 12 }}
                    onClick={() => props.onRerunCampaignOnCommit(commitB)}
                    data-testid="trends-rerun-candidate-btn"
                  >
                    <Play size={12} aria-hidden="true" />
                    <span>Uruchom warianty domyślne na B bez przemiatania</span>
                  </button>
                ) : null}
              </div>
            ) : null}

            {commitB ? (
              <p className="tl-surface-card__subtitle" role="status">
                {!commitA ? "Porównanie wymaga wyników z dwóch różnych rewizji." :
                  abRows.length ? "W tabeli A/B są tylko serie z tą samą wersją badania, skryptem i ustawieniami." :
                    "Wybrane rewizje nie mają wspólnych serii o tej samej wersji badania, skrypcie i ustawieniach."}
              </p>
            ) : null}
            {abRows.length > 0 ? (
              <div className="tl-table-scroll" tabIndex={0} role="region" aria-label="Porównanie rewizji A i B" style={{ marginTop: 10 }}>
                <table className="tl-table">
                  <thead>
                    <tr>
                      <th scope="col">Solver</th>
                      <th scope="col" title={commitA}>Baza A ({formatCheckoutGroupBadge(commitA)})</th>
                      <th scope="col" title={commitB}>Kandydat B ({formatCheckoutGroupBadge(commitB)})</th>
                      <th scope="col">Δ (B − A) [{trends.unit}]</th>
                    </tr>
                  </thead>
                  <tbody>
                    {abRows.map((row) => (
                      <tr key={`${row.seriesKey}::${commitA}::${commitB}`}>
                        <td><strong>{row.label}</strong> · <code title={row.seriesKey}>{row.seriesKey.slice(0, 8)}</code></td>
                        <td className="tl-mono">{formatScientific(row.ptA.median_value, 4)} (n={row.ptA.run_count})</td>
                        <td className="tl-mono">{formatScientific(row.ptB.median_value, 4)} (n={row.ptB.run_count})</td>
                        <td className="tl-mono" style={{ fontWeight: 600 }}>
                          {row.delta > 0 ? "+" : ""}{formatScientific(row.delta, 3)}
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            ) : null}
          </>
        ) : (
          <p style={{ margin: "12px 0 0", fontSize: 12.5, color: "var(--fm-text-secondary)" }}>
            Brak wyników dla wybranej wielkości i urządzenia.
          </p>
        )}
      </div>

      {/* Expandable repetition rows */}
      {trends && trends.series.length > 0 ? (
        <div className="tl-surface-card">
          <h4 style={{ margin: "0 0 10px", fontSize: 13.5, fontWeight: 600 }}>
            Powtórzenia i rozrzut wyników
          </h4>
          <div className="tl-table-scroll" tabIndex={0} role="region" aria-label="Wyniki rewizji i powtórzenia">
            <table className="tl-table">
              <thead>
                <tr>
                  <th scope="col"><span className="tl-sr-only">Szczegóły</span></th>
                  <th scope="col">Rewizja</th>
                  <th scope="col">Solver</th>
                  <th scope="col">Węzeł / GPU</th>
                  <th scope="col">Próby (n)</th>
                  <th scope="col">Mediana [{trends.unit}]</th>
                  <th scope="col">Zakres i odchylenie σ</th>
                  <th scope="col">Czas / VRAM</th>
                  <th scope="col">Kryteria</th>
                </tr>
              </thead>
              <tbody>
                {trends.series.flatMap((s) =>
                  s.points.map((pt) => {
                    const rowKey = `${s.series_key}::${pt.commit_sha}`;
                    const isOpen = expandedKey === rowKey;
                    const hostNodes = Array.from(
                      new Set(pt.runs.map((r) => r.host_node_id).filter((h): h is string => Boolean(h))),
                    );
                    const revision = formatCheckoutGroupBadge(pt.commit_sha);
                    const toggle = () => setExpandedKey(isOpen ? null : rowKey);
                    return [
                      <tr key={rowKey} className="tl-trend-row" data-expanded={isOpen} onClick={toggle}>
                        <td>
                          <button
                            type="button" className="tl-icon-btn"
                            aria-expanded={isOpen}
                            aria-label={`${isOpen ? "Zwiń" : "Rozwiń"} próby ${s.label}, ${revision}`}
                            onClick={event => {
                              event.stopPropagation();
                              toggle();
                            }}
                          >
                            {isOpen ? <ChevronDown size={16} aria-hidden="true" /> : <ChevronRight size={16} aria-hidden="true" />}
                          </button>
                        </td>
                        <td className="tl-mono">
                          <strong title={pt.commit_sha}>{revision}</strong>
                          {pt.ref_label ? <div className="tl-result-detail">{pt.ref_label}</div> : null}
                          {pt.is_dirty ? <span className="tl-pill tl-pill--warn">Zmiany lokalne</span> : null}
                          {!s.comparable ? <span className="tl-pill">Poza A/B</span> : null}
                        </td>
                        <td>
                          {s.label}
                          <div className="tl-result-detail" title={s.series_key}>Seria {s.series_key.slice(0, 8)}</div>
                        </td>
                        <td>
                          <div>{hostNodes.join(", ") || "—"}</div>
                          <div className="tl-result-detail" title={pt.gpu_uuids?.join(", ")}>
                            {pt.gpu_labels.join(", ") || pt.gpu_uuids?.join(", ") ||
                              (s.comparable ? s.device.toUpperCase() : "Brak potwierdzenia")}
                          </div>
                        </td>
                        <td className="tl-mono">{pt.run_count}</td>
                        <td className="tl-mono" style={{ fontWeight: 600 }}>
                          {formatScientific(pt.median_value, 4)}
                        </td>
                        <td className="tl-mono">
                          [{formatScientific(pt.min_value, 3)} – {formatScientific(pt.max_value, 3)}]
                          <br />σ = {formatScientific(pt.stddev_value, 2)}
                        </td>
                        <td className="tl-mono">
                          {formatDurationMs(pt.median_duration_ms)} · {formatBytes(pt.median_vram_bytes)}
                        </td>
                        <td className="tl-mono">
                          <span title={s.version_id}>v{s.version_number}</span>
                          {s.expected_value !== null && s.threshold !== null ? (
                            <div>{formatScientific(s.expected_value, 4)} ± {formatScientific(s.threshold, 3)} {s.unit}</div>
                          ) : null}
                        </td>
                      </tr>,
                      ...(isOpen
                        ? [
                            <tr key={`${rowKey}-details`} className="tl-expanded-subrow">
                              <td colSpan={9}>
                                <div className="tl-subrow-box">
                                  {pt.runs.map((r) => (
                                    <div key={r.attempt_id} className="tl-subrow-item">
                                      {s.effective_script_sha256 ? (
                                        <span className="tl-mono" title={s.effective_script_sha256}>
                                          Skrypt {s.effective_script_sha256.slice(0, 12)}
                                        </span>
                                      ) : null}
                                      <span className="tl-mono">{r.lab_run_id}</span>
                                      <span className="tl-pill tl-pill--mono" title={pt.commit_sha}>
                                        {revision}
                                      </span>
                                      <span className="tl-pill tl-pill--mono">{r.version_id}</span>
                                      <span className="tl-mono">
                                        Węzeł <strong>{r.host_node_id ?? "—"}</strong>
                                      </span>
                                      {r.gpu_model || r.gpu_uuid ? (
                                        <span className="tl-mono" title={r.gpu_uuid ?? undefined}>
                                          GPU {r.gpu_model ?? ""} {r.gpu_uuid ?? ""}
                                        </span>
                                      ) : null}
                                      <span className="tl-mono">
                                        Wartość <strong>{formatScientific(r.actual_value, 5)}</strong>
                                      </span>
                                      {r.abs_error !== null ? (
                                        <span className="tl-mono">
                                          |Δ|={formatScientific(r.abs_error, 3)}
                                        </span>
                                      ) : null}
                                      <span className="tl-mono">
                                        {formatDurationMs(r.duration_ms)}
                                        {r.vram_peak_bytes ? ` · ${formatBytes(r.vram_peak_bytes)}` : ""}
                                      </span>
                                      <span
                                        className={`tl-pill ${
                                          r.verdict === "passed"
                                            ? "tl-pill--ok"
                                            : r.verdict === "failed"
                                              ? "tl-pill--danger"
                                              : ""
                                        }`}
                                      >
                                        {verdictLabelPl(r.verdict)}
                                      </span>
                                      <button
                                        type="button"
                                        className="fm-button fm-button--ghost"
                                        aria-label={`Otwórz próbę ${r.lab_run_id} w kolejce`}
                                        onClick={(e) => {
                                          e.stopPropagation();
                                          props.onOpenRun(r.lab_run_id);
                                        }}
                                      >
                                        <ExternalLink size={11} aria-hidden="true" />
                                        <span>Otwórz próbę</span>
                                      </button>
                                    </div>
                                  ))}
                                </div>
                              </td>
                            </tr>,
                          ]
                        : []),
                    ];
                  }),
                )}
              </tbody>
            </table>
          </div>
        </div>
      ) : null}
    </div>
  );
}

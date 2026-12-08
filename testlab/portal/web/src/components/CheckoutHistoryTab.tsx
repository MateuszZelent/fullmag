import {
  ChevronDown,
  ChevronRight,
  ExternalLink,
  GitCommitHorizontal,
  Play,
  RefreshCw,
} from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import type {
  CheckoutTrendPoint,
  StudyCheckoutTrendsResponse,
} from "@testlab/contracts";
import { testlabApi } from "../api/client";
import {
  formatBytes,
  formatDurationMs,
  formatScientific,
  getSeriesColor,
} from "../model/v3Helpers";

export interface CheckoutHistoryTabProps {
  readonly scenarioId: string;
  readonly refreshNonce?: number;
  readonly onOpenRun: (labRunId: string) => void;
  readonly onRerunCampaignOnCommit: (commitSha: string) => void;
}

export function CheckoutHistoryTab(props: CheckoutHistoryTabProps) {
  const [trends, setTrends] = useState<StudyCheckoutTrendsResponse | null>(null);
  const [selectedMetric, setSelectedMetric] = useState<string>("");
  const [commitA, setCommitA] = useState<string>("");
  const [commitB, setCommitB] = useState<string>("");
  const [expandedKey, setExpandedKey] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  const canvasRef = useRef<HTMLCanvasElement | null>(null);

  const loadTrends = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const data = await testlabApi.getStudyCheckoutTrends(props.scenarioId, {
        metric: selectedMetric || undefined,
        limitCommits: 30,
      });
      setTrends(data);
      if (!selectedMetric && data.metric_key) {
        setSelectedMetric(data.metric_key);
      }
      const allCommits = Array.from(
        new Set(data.series.flatMap((s) => s.points.map((p) => p.commit_sha))),
      );
      if (allCommits.length >= 2) {
        if (!commitA) setCommitA(allCommits[allCommits.length - 2]!);
        if (!commitB) setCommitB(allCommits[allCommits.length - 1]!);
      } else if (allCommits.length === 1) {
        if (!commitB) setCommitB(allCommits[0]!);
      }
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setLoading(false);
    }
  }, [props.scenarioId, selectedMetric, commitA, commitB]);

  useEffect(() => {
    void loadTrends();
  }, [loadTrends, props.refreshNonce]);

  const orderedCommits = useMemo(() => {
    if (!trends) return [];
    const seen = new Map<string, { sha: string; shortSha: string; refLabel: string | null }>();
    for (const s of trends.series) {
      for (const p of s.points) {
        if (!seen.has(p.commit_sha)) {
          seen.set(p.commit_sha, {
            sha: p.commit_sha,
            shortSha: p.short_sha,
            refLabel: p.ref_label,
          });
        }
      }
    }
    return [...seen.values()];
  }, [trends]);

  // Draw Multi-Solver Canvas 2D Trend Chart with min-max dispersion bars
  useEffect(() => {
    if (!trends || orderedCommits.length === 0) return;
    const canvas = canvasRef.current;
    if (!canvas) return;

    const styles = getComputedStyle(document.documentElement);
    const bg = styles.getPropertyValue("--fm-surface-elevated").trim() || "#1e1e2e";
    const grid = styles.getPropertyValue("--fm-border-subtle").trim() || "#313244";
    const text = styles.getPropertyValue("--fm-text-secondary").trim() || "#a6adc8";

    const dpr = Math.min(2, window.devicePixelRatio || 1);
    const cssW = canvas.clientWidth || 760;
    const cssH = canvas.clientHeight || 250;
    canvas.width = Math.round(cssW * dpr);
    canvas.height = Math.round(cssH * dpr);
    const ctx = canvas.getContext("2d");
    if (!ctx) return;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);

    const pad = { top: 20, right: 24, bottom: 40, left: 70 };
    const plotW = Math.max(40, cssW - pad.left - pad.right);
    const plotH = Math.max(40, cssH - pad.top - pad.bottom);

    ctx.fillStyle = bg;
    ctx.fillRect(0, 0, cssW, cssH);

    const allVals: number[] = [];
    for (const s of trends.series) {
      for (const p of s.points) {
        allVals.push(p.min_value, p.max_value, p.median_value);
      }
    }
    if (trends.threshold !== null && Number.isFinite(trends.threshold)) {
      allVals.push(trends.threshold);
    }
    let yMin = allVals.length > 0 ? Math.min(...allVals) : 0;
    let yMax = allVals.length > 0 ? Math.max(...allVals) : 1;
    if (Math.abs(yMax - yMin) < 1e-15) {
      yMin -= 1;
      yMax += 1;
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

    // Horizontal grid & Y ticks
    ctx.strokeStyle = grid;
    ctx.fillStyle = text;
    ctx.font = "11px monospace";
    ctx.textAlign = "right";
    ctx.textBaseline = "middle";
    for (let t = 0; t <= 4; t += 1) {
      const yv = yMin + (t / 4) * (yMax - yMin);
      const py = toY(yv);
      ctx.beginPath();
      ctx.moveTo(pad.left, py);
      ctx.lineTo(pad.left + plotW, py);
      ctx.stroke();
      ctx.fillText(formatScientific(yv, 2), pad.left - 8, py);
    }

    // X commit labels
    ctx.textAlign = "center";
    ctx.textBaseline = "top";
    orderedCommits.forEach((c, idx) => {
      const px = toX(idx);
      ctx.beginPath();
      ctx.moveTo(px, pad.top);
      ctx.lineTo(px, pad.top + plotH);
      ctx.stroke();
      ctx.fillText(c.shortSha, px, pad.top + plotH + 8);
    });

    // Threshold line
    if (trends.threshold !== null && Number.isFinite(trends.threshold)) {
      const ty = toY(trends.threshold);
      if (ty >= pad.top && ty <= pad.top + plotH) {
        ctx.strokeStyle = "rgba(166, 227, 161, 0.7)";
        ctx.setLineDash([5, 4]);
        ctx.beginPath();
        ctx.moveTo(pad.left, ty);
        ctx.lineTo(pad.left + plotW, ty);
        ctx.stroke();
        ctx.setLineDash([]);
      }
    }

    // Series polylines + min/max error bars
    trends.series.forEach((s, sIdx) => {
      const color = getSeriesColor(sIdx, s.solver_engine);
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
        .filter((x): x is NonNullable<typeof x> => x !== null);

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
  }, [trends, orderedCommits]);

  // Compute A vs B comparison rows per solver
  const abRows = useMemo(() => {
    if (!trends || !commitA || !commitB) return [];
    return trends.series.map((s) => {
      const ptA: CheckoutTrendPoint | undefined = s.points.find((p) => p.commit_sha === commitA);
      const ptB: CheckoutTrendPoint | undefined = s.points.find((p) => p.commit_sha === commitB);
      const delta =
        ptA && ptB ? ptB.median_value - ptA.median_value : null;
      return {
        seriesKey: s.series_key,
        label: s.label,
        ptA,
        ptB,
        delta,
      };
    });
  }, [trends, commitA, commitB]);

  return (
    <div className="tl-trends-workspace" data-testid="checkout-history-tab">
      <div className="tl-surface-card">
        <div className="tl-results-toolbar">
          <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
            <GitCommitHorizontal size={16} style={{ color: "var(--fm-hue-physics)" }} aria-hidden="true" />
            <h3 style={{ margin: 0, fontSize: 14, fontWeight: 600 }}>
              Historia wyników i dryf liczbowy między checkoutami (A/B)
            </h3>
          </div>
          <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
            {trends && trends.available_metrics.length > 0 ? (
              <label className="tl-inline-control">
                <span>Obserwabla:</span>
                <select
                  className="tl-select"
                  value={selectedMetric || trends.metric_key}
                  onChange={(e) => setSelectedMetric(e.target.value)}
                >
                  {trends.available_metrics.map((m) => (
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
              onClick={() => void loadTrends()}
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

        {loading && !trends ? (
          <p style={{ margin: "12px 0 0", fontSize: 12.5, color: "var(--fm-text-secondary)" }}>
            Ładowanie trendów po commitach…
          </p>
        ) : trends && trends.series.length > 0 ? (
          <>
            <div style={{ display: "flex", flexWrap: "wrap", gap: 6, margin: "10px 0" }}>
              {trends.series.map((s, idx) => (
                <span key={s.series_key} className="tl-series-chip">
                  <span
                    className="tl-series-dot"
                    style={{ background: getSeriesColor(idx, s.solver_engine) }}
                  />
                  <span>{s.label}</span>
                  <span className="tl-mono" style={{ fontSize: 11, color: "var(--fm-text-muted)" }}>
                    ({s.points.length} pkt)
                  </span>
                </span>
              ))}
            </div>

            <canvas
              ref={canvasRef}
              className="tl-canvas-chart"
              style={{ height: 250, marginBottom: 14 }}
            />

            {/* Base A vs Candidate B Comparison Bar */}
            {orderedCommits.length >= 1 ? (
              <div className="tl-ab-bar">
                <label className="tl-inline-control">
                  <span>Baza A:</span>
                  <select
                    className="tl-select tl-input--mono"
                    value={commitA}
                    onChange={(e) => setCommitA(e.target.value)}
                  >
                    <option value="">Wybierz bazę A…</option>
                    {orderedCommits.map((c) => (
                      <option key={c.sha} value={c.sha}>
                        {c.shortSha} {c.refLabel ? `(${c.refLabel})` : ""}
                      </option>
                    ))}
                  </select>
                </label>

                <label className="tl-inline-control">
                  <span>Kandydat B:</span>
                  <select
                    className="tl-select tl-input--mono"
                    value={commitB}
                    onChange={(e) => setCommitB(e.target.value)}
                  >
                    <option value="">Wybierz kandydata B…</option>
                    {orderedCommits.map((c) => (
                      <option key={c.sha} value={c.sha}>
                        {c.shortSha} {c.refLabel ? `(${c.refLabel})` : ""}
                      </option>
                    ))}
                  </select>
                </label>

                {commitB && !commitB.startsWith("run:") ? (
                  <button
                    type="button"
                    className="fm-button fm-button--primary"
                    style={{ fontSize: 12, paddingInline: 12 }}
                    onClick={() => props.onRerunCampaignOnCommit(commitB)}
                    data-testid="trends-rerun-candidate-btn"
                  >
                    <Play size={12} aria-hidden="true" />
                    <span>Powtórz serię na {commitB.slice(0, 8)}</span>
                  </button>
                ) : null}
              </div>
            ) : null}

            {abRows.length > 0 ? (
              <div className="tl-table-scroll" tabIndex={0} role="region" aria-label="Porównanie A/B między checkoutami" style={{ marginTop: 10 }}>
                <table className="tl-table">
                  <thead>
                    <tr>
                      <th scope="col">Solver</th>
                      <th scope="col">Baza A ({commitA.slice(0, 8)})</th>
                      <th scope="col">Kandydat B ({commitB.slice(0, 8)})</th>
                      <th scope="col">Zmiana Δ (B − A)</th>
                    </tr>
                  </thead>
                  <tbody>
                    {abRows.map((row) => (
                      <tr key={row.seriesKey}>
                        <td><strong>{row.label}</strong></td>
                        <td className="tl-mono">
                          {row.ptA
                            ? `${formatScientific(row.ptA.median_value, 4)} (n=${row.ptA.run_count})`
                            : "—"}
                        </td>
                        <td className="tl-mono">
                          {row.ptB
                            ? `${formatScientific(row.ptB.median_value, 4)} (n=${row.ptB.run_count})`
                            : "—"}
                        </td>
                        <td className="tl-mono" style={{ fontWeight: 600 }}>
                          {row.delta !== null
                            ? `${row.delta >= 0 ? "+" : ""}${formatScientific(row.delta, 3)}`
                            : "—"}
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
            Brak zaindeksowanych metryk liczbowych w historii tego badania. Po ukończeniu pierwszej
            kampanii każdy commit pojawi się na wykresie trendu wraz z rozrzutem powtórzeń.
          </p>
        )}
      </div>

      {/* Expandable repetition rows */}
      {trends && trends.series.length > 0 ? (
        <div className="tl-surface-card">
          <h4 style={{ margin: "0 0 10px", fontSize: 13.5, fontWeight: 600 }}>
            Powtórzenia, rozrzut i wersje kryteriów (kliknij wiersz, aby rozwinąć próby)
          </h4>
          <div className="tl-table-scroll" tabIndex={0} role="region" aria-label="Historia punktów checkoutów i powtórzeń">
            <table className="tl-table">
              <thead>
                <tr>
                  <th scope="col" style={{ width: 28 }} />
                  <th scope="col">Commit / Ref</th>
                  <th scope="col">Solver</th>
                  <th scope="col">Próby (n)</th>
                  <th scope="col">Mediana [{trends.unit}]</th>
                  <th scope="col">Rozrzut [min .. max] / σ</th>
                  <th scope="col">Czas / VRAM</th>
                  <th scope="col">Kryteria</th>
                </tr>
              </thead>
              <tbody>
                {trends.series.flatMap((s) =>
                  s.points.map((pt) => {
                    const rowKey = `${s.series_key}::${pt.commit_sha}`;
                    const isOpen = expandedKey === rowKey;
                    return [
                      <tr
                        key={rowKey}
                        style={{ cursor: "pointer" }}
                        onClick={() => setExpandedKey(isOpen ? null : rowKey)}
                      >
                        <td>
                          {isOpen ? (
                            <ChevronDown size={13} aria-hidden="true" />
                          ) : (
                            <ChevronRight size={13} aria-hidden="true" />
                          )}
                        </td>
                        <td className="tl-mono">
                          <strong>{pt.short_sha}</strong>
                          {pt.ref_label ? ` (${pt.ref_label})` : ""}
                          {pt.is_dirty ? (
                            <span className="tl-pill tl-pill--warn" style={{ marginLeft: 4 }}>
                              DIRTY
                            </span>
                          ) : null}
                        </td>
                        <td>{s.label}</td>
                        <td className="tl-mono">{pt.run_count}</td>
                        <td className="tl-mono" style={{ fontWeight: 600 }}>
                          {formatScientific(pt.median_value, 4)}
                        </td>
                        <td className="tl-mono" style={{ fontSize: 11 }}>
                          [{formatScientific(pt.min_value, 3)} .. {formatScientific(pt.max_value, 3)}]
                          {" · σ="}
                          {formatScientific(pt.stddev_value, 2)}
                        </td>
                        <td className="tl-mono" style={{ fontSize: 11 }}>
                          {formatDurationMs(pt.median_duration_ms)} · {formatBytes(pt.median_vram_bytes)}
                        </td>
                        <td className="tl-mono" style={{ fontSize: 11 }}>
                          {pt.criteria_versions.join(", ")}
                        </td>
                      </tr>,
                      ...(isOpen
                        ? [
                            <tr key={`${rowKey}-details`} className="tl-expanded-subrow">
                              <td colSpan={8}>
                                <div className="tl-subrow-box">
                                  {pt.runs.map((r) => (
                                    <div key={r.lab_run_id} className="tl-subrow-item">
                                      <span className="tl-mono">{r.lab_run_id}</span>
                                      <span className="tl-pill tl-pill--mono">{r.version_id}</span>
                                      <span className="tl-mono">
                                        wartość: <strong>{formatScientific(r.actual_value, 5)}</strong>
                                      </span>
                                      {r.abs_error !== null ? (
                                        <span className="tl-mono">
                                          |Δ|={formatScientific(r.abs_error, 3)}
                                        </span>
                                      ) : null}
                                      <span className="tl-mono">{formatDurationMs(r.duration_ms)}</span>
                                      <span
                                        className={`tl-pill ${
                                          r.verdict === "passed"
                                            ? "tl-pill--ok"
                                            : r.verdict === "failed"
                                              ? "tl-pill--danger"
                                              : ""
                                        }`}
                                      >
                                        {r.verdict ?? "—"}
                                      </span>
                                      <button
                                        type="button"
                                        className="fm-button fm-button--ghost"
                                        style={{ fontSize: 11, paddingInline: 8, minHeight: 22 }}
                                        onClick={(e) => {
                                          e.stopPropagation();
                                          props.onOpenRun(r.lab_run_id);
                                        }}
                                      >
                                        <ExternalLink size={11} aria-hidden="true" />
                                        <span>Kolejka</span>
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

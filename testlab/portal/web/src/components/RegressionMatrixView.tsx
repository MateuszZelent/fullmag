import {
  AlertOctagon,
  CheckCircle2,
  Clock,
  GitBranch,
  HelpCircle,
  Play,
  RefreshCw,
} from "lucide-react";
import { useEffect, useId, useMemo, useState } from "react";

import type {
  ExecutionLane,
  ProductArea,
  RegressionMatrixCell,
  RegressionMatrixResponse,
  ScenarioFreshnessStatus,
  ScenarioRecord,
  TestLevel,
} from "@testlab/contracts";
import { testlabApi, type RemoteStatusResponse } from "../api/client";
import { usePortalReadOnly } from "../hooks/usePortalReadOnly";
import {
  filterScenariosV2,
  formatUtcDateTime,
  laneLabel,
  matrixSummaryFromCatalog,
  selectMatrixReruns,
  summarizeFreshnessCounts,
  type FreshnessSummaryCounts,
  productAreaLabel,
  shortSha,
  testLevelLabel,
  verdictLabelPl,
} from "../model/v2Helpers";
import { ConfirmDialog } from "./ConfirmDialog";
import { FreshnessBadge } from "./FreshnessBadge";

export interface MatrixRunSelection {
  refName: string;
  includeNeverRun: boolean;
  ids: readonly string[];
  head: string | null;
}

export interface RegressionMatrixViewProps {
  readonly freshnessSummary?: FreshnessSummaryCounts | null;
  readonly catalogCounts?: FreshnessSummaryCounts | null;
  readonly scenarios?: readonly ScenarioRecord[];
  readonly remoteStatus: RemoteStatusResponse | null;
  readonly syncingRemote: boolean;
  readonly rerunningImpacted: boolean;
  readonly refreshNonce?: number;
  readonly onSyncRemote: () => void;
  readonly onRerunImpacted: (options: MatrixRunSelection) => void;
  readonly onOpenScenarioHistory: (scenarioId: string) => void;
  readonly onOpenRun: (labRunId: string) => void;
}

function cellShortCode(cell: RegressionMatrixCell): string {
  switch (cell.verdict) {
    case "passed":
      return "PASS";
    case "failed":
      return "FAIL";
    case "incomplete":
      return "INC";
    case "infra_error":
      return "ERR";
    case "timed_out":
      return "TIME";
    case "cancelled":
      return "CANC";
    default:
      return cell.status === "running" ? "RUN" : "QUE";
  }
}

function cellToneClass(cell: RegressionMatrixCell): string {
  if (cell.verdict === "passed") return "tl-matrix-cell--ok";
  if (cell.verdict === "failed" || cell.verdict === "infra_error" || cell.verdict === "timed_out") {
    return "tl-matrix-cell--danger";
  }
  if (cell.verdict === "incomplete" || cell.verdict === "cancelled") {
    return "tl-matrix-cell--warn";
  }
  return "tl-matrix-cell--running";
}

export function RegressionMatrixView(props: RegressionMatrixViewProps) {
  const readOnly = usePortalReadOnly();
  const [branch, setBranch] = useState("master");
  const [testLevel, setTestLevel] = useState<TestLevel | "">("");
  const [productArea, setProductArea] = useState<ProductArea | "">("");
  const [purpose, setPurpose] = useState("");
  const [lane, setLane] = useState<ExecutionLane | "">("");
  const [freshnessFilter, setFreshnessFilter] = useState<ScenarioFreshnessStatus | "untested" | "">("");
  const [includeNeverRun, setIncludeNeverRun] = useState(false);

  const [selection, setSelection] = useState<MatrixRunSelection | null>(null);
  const [revision, retry] = useState(0);
  const [reply, setReply] = useState<{ key: string; value?: RegressionMatrixResponse; error?: string }>();
  const captionId = useId();
  const key = JSON.stringify([branch, testLevel, productArea, purpose, lane, props.refreshNonce, revision]);
  const loading = reply?.key !== key;
  const matrix = loading ? null : reply?.value;
  const error = !loading && reply?.error;

  useEffect(() => {
    let active = true;
    void testlabApi.getRegressionMatrix({
      branch,
      test_level: testLevel || undefined,
      product_area: productArea || undefined,
      purpose: purpose || undefined,
      lane: lane || undefined,
      limit_commits: 12,
    }).then(value => {
      if (active) setReply({ key, value });
    }).catch(err => {
      if (active) setReply({ key, error: err instanceof Error ? err.message : "Błąd połączenia." });
    });
    return () => { active = false; };
  }, [key, branch, lane, productArea, purpose, testLevel]);

  const visibleRows = useMemo(() => {
    if (!matrix) return [];
    if (!freshnessFilter) return matrix.rows;
    if (freshnessFilter === "untested") {
      return matrix.rows.filter((r) => {
        const st = r.freshness?.status ?? "never_run";
        return st === "never_run" || st === "unknown";
      });
    }
    return matrix.rows.filter((r) => (r.freshness?.status ?? "never_run") === freshnessFilter);
  }, [freshnessFilter, matrix]);

  const availableBranches = props.remoteStatus?.branches ?? [];
  const headRef = branch === "master" ? props.remoteStatus?.master :
    availableBranches.find(ref => ref.ref_name === branch);
  const effectiveFreshnessSummary = props.freshnessSummary ?? props.catalogCounts ?? null;
  const unfilteredMaster = branch === "master" && !testLevel && !productArea && !purpose && !lane;
  const filteredCatalogScenarios = useMemo(() => {
    if (branch !== "master" || !props.scenarios) return null;
    const base = filterScenariosV2(props.scenarios, {
      testLevel: testLevel || undefined,
      productArea: productArea || undefined,
      purpose: purpose || undefined,
    });
    return lane ? base.filter((sc) => sc.requested_lane === lane) : base;
  }, [branch, lane, productArea, props.scenarios, purpose, testLevel]);
  const fallbackCatalogSummary = unfilteredMaster
    ? matrixSummaryFromCatalog(effectiveFreshnessSummary)
    : filteredCatalogScenarios
      ? matrixSummaryFromCatalog(summarizeFreshnessCounts(filteredCatalogScenarios))
      : null;
  const summary = matrix?.summary ?? fallbackCatalogSummary;
  const fallbackRerunIds = useMemo(() => {
    if (readOnly || matrix || !filteredCatalogScenarios) return [];
    const matchingStatus = filteredCatalogScenarios.filter((sc) => {
      if (!freshnessFilter) return true;
      const st = sc.freshness?.status ?? "never_run";
      if (freshnessFilter === "untested") return st === "never_run" || st === "unknown";
      return st === freshnessFilter;
    });
    return matchingStatus
      .filter(
        (sc) =>
          sc.freshness?.status === "needs_rerun" ||
          (includeNeverRun && (sc.freshness?.status ?? "never_run") === "never_run"),
      )
      .map((sc) => sc.scenario_id);
  }, [filteredCatalogScenarios, freshnessFilter, includeNeverRun, matrix, readOnly]);
  const rerunIds = readOnly
    ? []
    : matrix
      ? selectMatrixReruns(visibleRows, includeNeverRun)
      : fallbackRerunIds;
  const rerunActionCount = rerunIds.length;

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 14 }} data-testid="regression-matrix-view">
      {!readOnly && <ConfirmDialog
        open={!!selection}
        title="Dodać wybrane testy do kolejki?"
        message={`Wybrano ${selection?.ids.length} z widocznych testów dla gałęzi ${selection?.refName} ${selection?.head ? "(" + shortSha(selection.head) + ")" : ""}. Hub sprawdzi ponownie aktualność testów przed zleceniem.`}
        confirmLabel="Dodaj do kolejki"
        onCancel={() => setSelection(null)}
        onConfirm={() => { if (selection) props.onRerunImpacted(selection); setSelection(null); }}
      />}
      {error && <div className="tl-alert tl-alert--danger" role="alert">
        Nie udało się pobrać macierzy. {error}{" "}
        <button type="button" className="fm-button fm-button--secondary" onClick={() => retry(n => n + 1)}>
          Spróbuj ponownie
        </button>
      </div>}
      {!matrix && summary && <p role="status" className="tl-matrix-source">
        Liczniki z katalogu dla <code>origin/master</code>. {loading && "Pobieranie wyników…"}
      </p>}
      <div className="tl-surface-card">
        <div className="tl-matrix-monitor-head">
          <div style={{ minWidth: 0 }}>
            <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
              <GitBranch size={16} aria-hidden="true" />
              <h2 className="tl-surface-card__title">
                Monitor zdalnego repozytorium i aktualność testów
              </h2>
              {props.remoteStatus?.repo ? (
                <span className="tl-pill tl-pill--mono">{props.remoteStatus.repo}</span>
              ) : null}
            </div>
            <p className="tl-surface-card__subtitle" style={{ marginTop: 4 }}>
              {headRef ? (
                <>
                  Rewizja <code>origin/{branch}</code>{" "}
                  <strong><code>{shortSha(headRef.commit_sha)}</code></strong>{" "}
                  ({formatUtcDateTime(headRef.commit_date)})
                  {headRef.commit_title ? ` — ${headRef.commit_title}` : ""}
                </>
              ) : (
                readOnly ? "Brak danych o bieżącej rewizji gałęzi." :
                "Nie znamy bieżącej rewizji gałęzi. Zsynchronizuj repozytorium, aby ją pobrać."
              )}
            </p>
            {props.remoteStatus?.last_sync ? (
              <div style={{ fontSize: 11, color: "var(--fm-text-muted)", marginTop: 3 }}>
                Ostatnia synchronizacja: {formatUtcDateTime(props.remoteStatus.last_sync.synced_at)}
                {" · "}gałęzi: {props.remoteStatus.last_sync.refs_synced}
                {" · "}PR: {props.remoteStatus.last_sync.prs_synced}
                {" · "}diffy: {props.remoteStatus.last_sync.diffs_synced}
                {" · "}raporty CI: {props.remoteStatus.last_sync.ci_reports_ingested}
              </div>
            ) : null}
          </div>

          {!readOnly && <div className="tl-card-actions-row">
            <button
              type="button"
              className="fm-button fm-button--secondary"
              style={{ paddingInline: 12 }}
              disabled={props.syncingRemote}
              onClick={props.onSyncRemote}
              data-testid="matrix-sync-remote-btn"
            >
              <RefreshCw
                size={13}
                className={props.syncingRemote ? "tl-spin" : undefined}
                aria-hidden="true"
              />
              <span>{props.syncingRemote ? "Synchronizacja…" : "Synchronizuj repozytorium"}</span>
            </button>

            <button
              type="button"
              className="fm-button fm-button--primary"
              style={{ paddingInline: 14 }}
              disabled={props.rerunningImpacted || rerunActionCount === 0}
              onClick={() => rerunActionCount > 0 && setSelection({
                refName: branch,
                includeNeverRun,
                ids: rerunIds,
                head: matrix?.remote_head_sha ?? headRef?.commit_sha ?? null,
              })}
              data-testid="matrix-rerun-impacted-btn"
            >
              <Play size={13} aria-hidden="true" />
              <span>
                {props.rerunningImpacted
                  ? "Kolejkowanie…"
                  : (matrix || summary) ? `Uruchom widoczne testy (${rerunActionCount})` : "Uruchom widoczne testy"}
              </span>
            </button>
          </div>}
        </div>

        {/* Freshness KPI Summary Cards (also act as quick status filters) */}
        <div className="tl-freshness-kpi-grid" role="group" aria-label="Filtruj macierz po aktualności">
          <button
            type="button"
            className="tl-kpi-card tl-kpi-card--danger"
            aria-pressed={freshnessFilter === "needs_rerun"}
            onClick={() =>
              setFreshnessFilter((prev) => (prev === "needs_rerun" ? "" : "needs_rerun"))
            }
            data-testid="kpi-needs-rerun"
          >
            <div className="tl-kpi-card__top">
              <AlertOctagon size={15} aria-hidden="true" />
              <span>Wymagają powtórzenia</span>
            </div>
            <strong className="tl-kpi-card__value">{summary?.needs_rerun_count ?? "—"}</strong>
            <span className="tl-kpi-card__hint">Zmiany bezpośrednio w kodzie objętym testem</span>
          </button>

          <button
            type="button"
            className="tl-kpi-card tl-kpi-card--warn"
            aria-pressed={freshnessFilter === "stale_unrelated"}
            onClick={() =>
              setFreshnessFilter((prev) => (prev === "stale_unrelated" ? "" : "stale_unrelated"))
            }
            data-testid="kpi-stale-unrelated"
          >
            <div className="tl-kpi-card__top">
              <Clock size={15} aria-hidden="true" />
              <span>Poza obszarem zmian</span>
            </div>
            <strong className="tl-kpi-card__value">{summary?.stale_unrelated_count ?? "—"}</strong>
            <span className="tl-kpi-card__hint">Nowsze commity bez wpływu na ścieżki testu</span>
          </button>

          <button
            type="button"
            className="tl-kpi-card tl-kpi-card--ok"
            aria-pressed={freshnessFilter === "current"}
            onClick={() =>
              setFreshnessFilter((prev) => (prev === "current" ? "" : "current"))
            }
            data-testid="kpi-current"
          >
            <div className="tl-kpi-card__top">
              <CheckCircle2 size={15} aria-hidden="true" />
              <span>Aktualne na HEAD</span>
            </div>
            <strong className="tl-kpi-card__value">{summary?.current_count ?? "—"}</strong>
            <span className="tl-kpi-card__hint">Czysto zweryfikowane na aktualnym SHA</span>
          </button>

          <button
            type="button"
            className="tl-kpi-card tl-kpi-card--muted"
            aria-pressed={freshnessFilter === "untested"}
            onClick={() =>
              setFreshnessFilter((prev) => (prev === "untested" ? "" : "untested"))
            }
            data-testid="kpi-never-run"
          >
            <div className="tl-kpi-card__top">
              <HelpCircle size={15} aria-hidden="true" />
              <span>Nieprzetestowane / brak diffu</span>
            </div>
            <strong className="tl-kpi-card__value">
              {summary ? summary.never_run_count + summary.unknown_count : "—"}
            </strong>
            <span className="tl-kpi-card__hint">Brak czystego wyniku lub diffu na gałęzi</span>
          </button>
        </div>

        {(!readOnly || freshnessFilter) && <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", flexWrap: "wrap", gap: 8, marginTop: 10 }}>
          {!readOnly && <label className="tl-inline-checkbox">
            <input
              type="checkbox"
              checked={includeNeverRun}
              onChange={(e) => setIncludeNeverRun(e.target.checked)}
            />
            <span>Uwzględnij też testy bez wyniku</span>
          </label>}
          {freshnessFilter ? (
            <button
              type="button"
              className="fm-button fm-button--ghost"
              style={{ minHeight: 24, paddingInline: 8, fontSize: 11 }}
              onClick={() => setFreshnessFilter("")}
            >
              Pokaż wszystkie statusy ({summary?.total_scenarios ?? "—"})
            </button>
          ) : null}
        </div>}
      </div>

      {/* Taxonomy filters & Matrix Grid */}
      <div className="tl-surface-card">
        <div className="tl-history-toolbar" style={{ marginBottom: 12 }}>
          <div>
            <h3 style={{ margin: 0, fontSize: 14, fontWeight: 600 }}>
              Macierz regresji (Scenariusz × Kompilacja)
            </h3>
            <p className="tl-surface-card__subtitle" style={{ marginTop: 2 }}>
              Nazwa scenariusza otwiera historię. Wybierz wynik, aby zobaczyć przebieg próby.
            </p>
          </div>

          <div className="tl-history-filters">
            <select
              className="tl-select tl-input--mono"
              style={{ width: 140 }}
              aria-label="Gałąź macierzy"
              value={branch}
              onChange={(e) => setBranch(e.target.value)}
            >
              <option value="master">master</option>
              {availableBranches
                .filter((b) => b.ref_name !== "master")
                .map((b) => (
                  <option key={b.ref_name} value={b.ref_name}>
                    {b.ref_name}
                  </option>
                ))}
            </select>

            <select
              className="tl-select"
              style={{ width: 140 }}
              aria-label="Poziom testu"
              value={testLevel}
              onChange={(e) => setTestLevel(e.target.value as TestLevel | "")}
            >
              <option value="">Wszystkie poziomy</option>
              <option value="unit">Jednostkowe</option>
              <option value="contract">Kontraktowe</option>
              <option value="integration">Integracyjne</option>
              <option value="physics_validation">Fizyka</option>
              <option value="ui_e2e">UI E2E</option>
              <option value="performance">Wydajność</option>
            </select>

            <select
              className="tl-select"
              style={{ width: 145 }}
              aria-label="Obszar produktu"
              value={productArea}
              onChange={(e) => setProductArea(e.target.value as ProductArea | "")}
            >
              <option value="">Wszystkie obszary</option>
              <option value="fdm">FDM</option>
              <option value="fem">FEM</option>
              <option value="mesh">Siatki</option>
              <option value="control_room">Control Room</option>
              <option value="api">API / OpenAPI</option>
              <option value="python_dsl">Python DSL</option>
              <option value="storage_build">Storage & Build</option>
              <option value="docs_contracts">Kontrakty</option>
            </select>

            <select
              className="tl-select"
              style={{ width: 145 }}
              aria-label="Cel testu"
              value={purpose}
              onChange={(e) => setPurpose(e.target.value)}
            >
              <option value="">Wszystkie cele</option>
              <option value="smoke">Smoke</option>
              <option value="pr_gate">Brama PR</option>
              <option value="regression">Regresja</option>
              <option value="scientific_qualification">Kwalifikacja naukowa</option>
              <option value="release_gate">Brama wydania</option>
            </select>

            <select
              className="tl-select tl-input--mono"
              style={{ width: 120 }}
              aria-label="Tor obliczeniowy"
              value={lane}
              onChange={(e) => setLane(e.target.value as ExecutionLane | "")}
            >
              <option value="">Wszystkie tory</option>
              <option value="fdm_cpu">FDM CPU</option>
              <option value="fdm_gpu">FDM GPU</option>
              <option value="fem_cpu">FEM CPU</option>
              <option value="fem_gpu">FEM GPU</option>
            </select>
          </div>
        </div>

        {error ? null : loading ? (
          <p role="status" className="tl-matrix-source">
            Ładowanie macierzy regresji…
          </p>
        ) : visibleRows.length === 0 ? (
          <p style={{ margin: 0, fontSize: 12, color: "var(--fm-text-muted)" }}>
            Brak scenariuszy spełniających wybrane filtry.
          </p>
        ) : (
          <div
            className="tl-table-region"
            tabIndex={0}
            role="region"
            aria-labelledby={captionId}
          >
            <table className="tl-table tl-matrix-table" data-testid="regression-matrix-table">
              <caption id={captionId} className="tl-sr-only">
                Macierz regresji scenariuszy względem kolejnych kompilacji na gałęzi {branch}
              </caption>
              <thead>
                <tr>
                  <th scope="col" className="tl-matrix-sticky-col">
                    Scenariusz i aktualność
                  </th>
                  {(matrix?.columns ?? []).map((col) => (
                    <th key={col.commit_sha} scope="col" className="tl-matrix-col-head">
                      <code>{col.short_sha}</code>
                      {col.ref_label ? (
                        <div className="tl-matrix-col-sub">{col.ref_label}</div>
                      ) : null}
                      <div className="tl-matrix-col-sub">
                        {formatUtcDateTime(col.commit_date ?? col.latest_run_at).slice(5, 16)}
                      </div>
                    </th>
                  ))}
                  {(matrix?.columns.length ?? 0) === 0 ? (
                    <th scope="col">Ostatnie kompilacje</th>
                  ) : null}
                </tr>
              </thead>
              <tbody>
                {visibleRows.map((row) => (
                  <tr
                    key={row.scenario_id}
                    className={
                      row.freshness?.status === "needs_rerun" ? "tl-matrix-row--impacted" : undefined
                    }
                  >
                    <th scope="row" className="tl-matrix-sticky-col">
                      <div className="tl-matrix-row-head">
                        <button
                          type="button"
                          className="tl-matrix-scenario-link"
                          onClick={() => props.onOpenScenarioHistory(row.scenario_id)}
                        >
                          {row.title}
                        </button>
                        <FreshnessBadge freshness={row.freshness} variant="pill" />
                      </div>
                      <div className="tl-matrix-row-meta">
                        <code>{row.scenario_id}</code>
                        <span className="tl-pill">{testLevelLabel(row.test_level)}</span>
                        <span className="tl-pill">{productAreaLabel(row.product_area)}</span>
                        {row.requested_lane ? (
                          <span className="tl-pill tl-pill--solver">
                            {laneLabel(row.requested_lane)}
                          </span>
                        ) : null}
                      </div>
                      {row.freshness?.status === "needs_rerun" &&
                      row.freshness.impacting_files.length > 0 ? (
                        <div className="tl-matrix-impact-line">
                          Zmienione:{" "}
                          <code>{row.freshness.impacting_files.slice(0, 2).join(", ")}</code>
                          {row.freshness.impacting_files.length > 2
                            ? ` (+${row.freshness.impacting_files.length - 2})`
                            : ""}
                        </div>
                      ) : null}
                    </th>

                    {(matrix?.columns ?? []).length === 0 ? (
                      <td style={{ fontSize: 11, color: "var(--fm-text-muted)" }}>
                        Brak wykonanych kompilacji dla wybranego zakresu.
                      </td>
                    ) : (
                      (matrix?.columns ?? []).map((col) => {
                        const cell = row.cells[col.commit_sha];
                        if (!cell) {
                          return (
                            <td key={col.commit_sha} className="tl-matrix-td">
                              <span className="tl-matrix-empty" aria-label="Brak wyniku">
                                —
                              </span>
                            </td>
                          );
                        }
                        return (
                          <td key={col.commit_sha} className="tl-matrix-td">
                            <button
                              type="button"
                              className={`tl-matrix-cell ${cellToneClass(cell)}`}
                              title={`${row.scenario_id} @ ${col.short_sha}: ${verdictLabelPl(cell.verdict, cell.status)} (${cell.version_id})${cell.target_dirty ? " · DIRTY" : ""}${cell.provenance_completeness !== "verified" ? ` · ${cell.provenance_completeness}` : ""}`}
                              onClick={() => props.onOpenRun(cell.lab_run_id)}
                            >
                              <span>{cellShortCode(cell)}</span>
                              {cell.target_dirty ? (
                                <span className="tl-matrix-cell__tag">D</span>
                              ) : cell.provenance_completeness !== "verified" ? (
                                <span className="tl-matrix-cell__tag">!</span>
                              ) : null}
                            </button>
                          </td>
                        );
                      })
                    )}
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </div>
    </div>
  );
}

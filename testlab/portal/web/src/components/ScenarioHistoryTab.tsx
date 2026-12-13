import {
  AlertOctagon,
  AlertTriangle,
  ArrowDown,
  ArrowUp,
  ArrowUpDown,
  CheckCircle2,
  ChevronDown,
  ChevronRight,
  ExternalLink,
  GitBranch,
  Play,
  RefreshCw,
  RotateCcw,
} from "lucide-react";
import { Fragment, useCallback, useEffect, useId, useState } from "react";

import type { ExecutionLane, ScenarioHistoryItem } from "@testlab/contracts";
import { usePortalReadOnly } from "../hooks/usePortalReadOnly";
import { testlabApi } from "../api/client";
import { useResultRequest } from "../model/useResultRequest";
import { formatCheckoutGroupBadge } from "../model/v3Helpers";
import {
  formatDurationMs,
  formatUtcDateTime,
  laneLabel,
  shortSha,
  verdictLabelPl,
  type HistorySortKey,
  type SortDirection,
} from "../model/v2Helpers";

export interface ScenarioHistoryTabProps {
  readonly scenarioId: string;
  readonly activeBranchLabel?: string;
  readonly refreshNonce?: number;
  readonly busy?: boolean;
  readonly onOpenRun: (labRunId: string) => void;
  readonly onRepeatRun: (runId: string) => void;
  readonly onRunCurrentBranch: () => void;
}

const SORT_COLUMNS: readonly {
  readonly key: HistorySortKey;
  readonly label: string;
}[] = [
  { key: "created_at", label: "Data (UTC)" },
  { key: "commit", label: "Rewizja" },
  { key: "lane", label: "Tor obliczeń" },
  { key: "version", label: "Wersja testu" },
  { key: "source", label: "Źródło" },
  { key: "verdict", label: "Wynik" },
  { key: "duration_ms", label: "Czas" },
];

function verdictPillClass(verdict: ScenarioHistoryItem["verdict"]): string {
  if (verdict === "passed") return "tl-pill--ok";
  if (verdict === "failed" || verdict === "infra_error" || verdict === "timed_out") {
    return "tl-pill--danger";
  }
  if (verdict === "incomplete" || verdict === "cancelled") return "tl-pill--warn";
  return "";
}

function formatJsonCompact(val: unknown): string {
  if (val === null || val === undefined) return "—";
  if (typeof val === "string" || typeof val === "number" || typeof val === "boolean") {
    return String(val);
  }
  try {
    return JSON.stringify(val);
  } catch {
    return String(val);
  }
}

const PAGE_SIZE = 50;
const SOURCE_LABELS = { portal: "Portal", ci: "CI", schedule: "Harmonogram", verification: "Weryfikacja" };

function caseStatusLabel(status: string) {
  switch (status) {
    case "passed": return "Zaliczony";
    case "failed": return "Niezaliczony";
    case "skipped": return "Pominięty";
    case "error": return "Błąd";
    default: return status;
  }
}

function HistoryAttemptCases({ item }: { item: ScenarioHistoryItem }) {
  const [retry, setRetry] = useState(0);
  const request = useCallback(async () => {
    const run = await testlabApi.getRun(item.lab_run_id);
    const attempt = run.attempts.find(a => a.attempt_id === item.attempt_id);
    if (!attempt?.cases?.length) throw new Error("Nie znaleziono przypadków tej próby w raporcie.");
    return attempt.cases;
  }, [item.lab_run_id, item.attempt_id]);
  const { data: cases, error } = useResultRequest(request, retry);
  if (error) return (
    <div role="alert" className="tl-results-notice">
      <span>{error}</span>
      <button type="button" className="fm-button fm-button--secondary" onClick={() => setRetry(v => v + 1)}>
        Spróbuj ponownie
      </button>
    </div>
  );
  if (!cases) return <span role="status">Wczytywanie przypadków testowych…</span>;
  return (
    <div>
      <div className="tl-section-kicker">Przypadki testowe ({cases.length})</div>
      <div className="tl-cases-mini-grid">
        {cases.map(tc => (
          <div key={tc.case_id} className="tl-case-chip">
            <span className={`tl-pill tl-pill--${tc.status === "passed" ? "ok" : tc.status === "skipped" ? "warn" : "danger"}`}>
              {caseStatusLabel(tc.status)}
            </span>
            <code>{tc.suite_name ? `${tc.suite_name}::${tc.name}` : tc.name}</code>
            {tc.duration_ms !== null ? <span className="tl-result-detail">{formatDurationMs(tc.duration_ms)}</span> : null}
            {tc.message ? <span className="tl-changed-case-msg">{tc.message}</span> : null}
          </div>
        ))}
      </div>
    </div>
  );
}

function RegressionRun({ item, label, onOpenRun }: {
  item: ScenarioHistoryItem;
  label: string;
  onOpenRun: ScenarioHistoryTabProps["onOpenRun"];
}) {
  const sha = item.executed_commit_sha;
  return (
    <div className="tl-fact-tile">
      <span className="tl-fact-tile__label">{label}</span>
      <div className="tl-regression-tile-body">
        <button
          type="button"
          className="tl-result-link"
          title={sha ?? item.lab_run_id}
          aria-label={`Otwórz próbę ${item.lab_run_id}`}
          onClick={() => onOpenRun(item.lab_run_id)}
        >
          <code>{formatCheckoutGroupBadge(sha ?? `run:${item.lab_run_id}`)}</code>
        </button>
        {item.resolved_lane ? <span className="tl-pill">{laneLabel(item.resolved_lane)}</span> : null}
        <code>{item.version_id}</code>
        <time dateTime={item.created_at}>{formatUtcDateTime(item.created_at)}</time>
      </div>
    </div>
  );
}

export function ScenarioHistoryTab(props: ScenarioHistoryTabProps) {
  return <ScenarioHistory key={props.scenarioId} {...props} />;
}

function ScenarioHistory(props: ScenarioHistoryTabProps) {
  const readOnly = usePortalReadOnly();
  const [offset, setOffset] = useState(0);
  const [manualRefresh, setManualRefresh] = useState(0);
  const revision = `${props.refreshNonce ?? 0}/${manualRefresh}`;
  const [branchFilter, setBranchFilter] = useState("");
  const [debouncedBranch, setDebouncedBranch] = useState("");
  const [verdictFilter, setVerdictFilter] = useState("");
  const [laneFilter, setLaneFilter] = useState<ExecutionLane | "">("");
  const [includeDirty, setIncludeDirty] = useState(true);
  const [sortKey, setSortKey] = useState<HistorySortKey>("created_at");
  const [sortDir, setSortDir] = useState<SortDirection>("desc");
  const [expandedRunId, setExpandedRunId] = useState<string | null>(null);
  const captionId = useId();

  useEffect(() => {
    if (branchFilter.trim() === debouncedBranch) return;
    const timer = setTimeout(() => {
      setOffset(0);
      setDebouncedBranch(branchFilter.trim());
    }, 250);
    return () => clearTimeout(timer);
  }, [branchFilter, debouncedBranch]);

  const requestHistory = useCallback(() => testlabApi.getScenarioHistory(props.scenarioId, {
    branch: debouncedBranch || undefined, verdict: verdictFilter || undefined, lane: laneFilter || undefined,
    include_dirty: includeDirty, limit: PAGE_SIZE, offset, sort: sortKey, direction: sortDir,
  }), [debouncedBranch, includeDirty, laneFilter, offset, props.scenarioId, sortDir, sortKey, verdictFilter]);
  const requestSummary = useCallback(() => testlabApi.getScenarioRegressionSummary(props.scenarioId, {
    branch: debouncedBranch || undefined, lane: laneFilter || undefined,
  }), [debouncedBranch, laneFilter, props.scenarioId]);

  const { data: page, error, loading } = useResultRequest(requestHistory, revision);
  const { data: summary, error: summaryError, loading: summarizing } = useResultRequest(requestSummary, revision);
  const items = page?.items ?? [];
  const total = page?.total ?? 0;
  useEffect(() => {
    if (page && offset && offset >= page.total) {
      setOffset(Math.max(0, Math.ceil(page.total / PAGE_SIZE) - 1) * PAGE_SIZE);
    }
  }, [page, offset]);

  const toggleSort = (colKey: HistorySortKey) => {
    setSortDir(sortKey === colKey ? (sortDir === "asc" ? "desc" : "asc") : colKey === "created_at" ? "desc" : "asc");
    setSortKey(colKey);
    setOffset(0);
  };

  const repeatTarget = summary?.first_failure ?? summary?.latest_run;
  const repeatTargetSha = repeatTarget?.executed_commit_sha ?? repeatTarget?.requested_commit_sha;
  const refresh = () => setManualRefresh(v => v + 1);
  const sortTitle = SORT_COLUMNS.find(column => column.key === sortKey)?.label;

  return (
    <div className="tl-results-stack tl-history-workspace" data-testid="scenario-history-tab">
      {summaryError ? (
        <div className="tl-results-notice" role="alert">
          <span>Nie udało się sprawdzić regresji. {summaryError}</span>
          <button type="button" className="fm-button fm-button--secondary" onClick={refresh}>Spróbuj ponownie</button>
        </div>
      ) : summarizing && !summary ? <p className="tl-result-detail">Sprawdzanie regresji…</p> : null}
      {summary ? (
        <div
          className={`tl-surface-card tl-regression-callout tl-regression-callout--${
            summary.state === "regressed" || summary.state === "initial_failure"
              ? "danger"
              : summary.state === "passing"
                ? "ok"
                : "muted"
          }`}
          data-testid="regression-summary-callout"
        >
          <div className="tl-regression-callout__head">
            <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
              {summary.state === "regressed" || summary.state === "initial_failure" ? (
                <AlertOctagon size={16} className="tl-stage-icon tl-stage-icon--fail" aria-hidden="true" />
              ) : summary.state === "passing" ? (
                <CheckCircle2 size={16} className="tl-stage-icon tl-stage-icon--ok" aria-hidden="true" />
              ) : (
                <GitBranch size={16} aria-hidden="true" />
              )}
              <h3 style={{ margin: 0, fontSize: 14, fontWeight: 600 }}>
                {summary.state === "regressed"
                  ? "Regresja względem ostatniego zaliczenia"
                  : summary.state === "initial_failure"
                    ? "Próba niezaliczona. Brak wcześniejszego zaliczenia w tej konfiguracji"
                    : summary.state === "passing"
                      ? "Ostatnia porównywalna próba zaliczona"
                      : "Brak porównywalnych prób bez zmian lokalnych"}
              </h3>
              {summary.scenario_version_changed ? (
                <span className="tl-pill tl-pill--warn">
                  <AlertTriangle size={11} aria-hidden="true" />
                  Zmieniła się definicja scenariusza
                </span>
              ) : null}
            </div>

            {!readOnly && <div className="tl-card-actions-row">
              {repeatTarget && repeatTargetSha ? (
                <button
                  type="button"
                  className="fm-button fm-button--secondary"
                  style={{ minHeight: 28, paddingInline: 10, fontSize: 12 }}
                  disabled={props.busy}
                  onClick={() => props.onRepeatRun(repeatTarget.lab_run_id)}
                  data-testid="history-repeat-commit-btn"
                >
                  <RotateCcw size={12} aria-hidden="true" />
                  <span>Powtórz próbę ({shortSha(repeatTargetSha)})</span>
                </button>
              ) : null}

              <button
                type="button"
                className="fm-button fm-button--primary"
                style={{ minHeight: 28, paddingInline: 10, fontSize: 12 }}
                disabled={props.busy}
                onClick={props.onRunCurrentBranch}
                data-testid="history-run-current-branch-btn"
              >
                <Play size={12} aria-hidden="true" />
                <span>
                  Uruchom na aktualnej gałęzi
                  {props.activeBranchLabel ? ` (${props.activeBranchLabel})` : ""}
                </span>
              </button>
            </div>}
          </div>

          {summary.last_comparable_pass || summary.first_failure ? (
            <div className="tl-regression-grid">
              {summary.last_comparable_pass ? (
                <RegressionRun label="Ostatnie zaliczenie" item={summary.last_comparable_pass} onOpenRun={props.onOpenRun} />
              ) : null}
              {summary.first_failure ? (
                <RegressionRun label="Pierwsza niezaliczona próba" item={summary.first_failure} onOpenRun={props.onOpenRun} />
              ) : null}
            </div>
          ) : null}
          {summary.latest_run ? (
            <p className="tl-result-detail tl-regression-scope">
              Porównanie różnych rewizji dla tej samej konfiguracji testu. Pomija zmiany lokalne i wyniki wzorcowe MuMax3.
            </p>
          ) : null}

          {summary.changed_assertions.length > 0 ? (
            <div className="tl-diff-detail-block" data-testid="changed-assertions-list">
              <div className="tl-section-kicker" style={{ marginBottom: 4 }}>
                Niespełnione asercje ({summary.changed_assertions.length})
              </div>
              <div className="tl-table-wrap" role="region" aria-label="Niespełnione asercje" tabIndex={0}>
                <table className="tl-table">
                  <thead>
                    <tr>
                      <th scope="col">Asercja</th>
                      <th scope="col">Rodzaj</th>
                      <th scope="col">Ostatnie zaliczenie</th>
                      <th scope="col">Pierwszy błąd</th>
                      <th scope="col">Oczekiwano / odchylenie</th>
                    </tr>
                  </thead>
                  <tbody>
                    {summary.changed_assertions.map((ca) => (
                      <tr key={ca.assertion_id}>
                        <td><code>{ca.assertion_id}</code></td>
                        <td><span className="tl-pill tl-pill--mono">{ca.kind}</span></td>
                        <td style={{ fontFamily: "var(--fm-font-mono)" }}>
                          {formatJsonCompact(ca.pass_observed)}
                        </td>
                        <td style={{ fontFamily: "var(--fm-font-mono)", color: "var(--fm-danger-text)" }}>
                          {formatJsonCompact(ca.fail_observed)}
                        </td>
                        <td style={{ fontFamily: "var(--fm-font-mono)", fontSize: 11 }}>
                          {formatJsonCompact(ca.expected)}
                          {ca.fail_deviation ? ` (${formatJsonCompact(ca.fail_deviation)})` : ""}
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            </div>
          ) : null}

          {summary.changed_cases.length > 0 ? (
            <div className="tl-diff-detail-block" data-testid="changed-cases-list">
              <div className="tl-section-kicker" style={{ marginBottom: 4 }}>
                Niezaliczone przypadki testowe ({summary.changed_cases.length})
              </div>
              <ul className="tl-changed-cases-ul">
                {summary.changed_cases.map((cc) => (
                  <li key={`${cc.suite_name ?? ""}:${cc.name}`}>
                    <code>{cc.suite_name ? `${cc.suite_name}::${cc.name}` : cc.name}</code>
                    {" — "}
                    <span className="tl-pill tl-pill--danger">{caseStatusLabel(cc.fail_status)}</span>
                    {cc.pass_status ? (
                      <span style={{ color: "var(--fm-text-muted)", marginLeft: 6 }}>
                        (poprzednio {caseStatusLabel(cc.pass_status)})
                      </span>
                    ) : null}
                    {cc.message ? (
                      <div className="tl-changed-case-msg">{cc.message}</div>
                    ) : null}
                  </li>
                ))}
              </ul>
            </div>
          ) : null}
        </div>
      ) : null}

      {/* History filter & sortable table card */}
      <div className="tl-surface-card">
        <div className="tl-history-toolbar">
          <div>
            <h3 style={{ margin: 0, fontSize: 14, fontWeight: 600 }}>
              Historia wyników{page ? ` (${total})` : ""}
            </h3>
            <p className="tl-surface-card__subtitle">
              Zobacz, na jakiej rewizji i w jakim środowisku wykonano każdą próbę.
            </p>
          </div>

          <div className="tl-history-filters">
            <input
              type="text"
              className="tl-input tl-input--mono"
              style={{ width: 150 }}
              aria-label="Filtruj historię po gałęzi"
              placeholder="Gałąź (np. master)"
              value={branchFilter}
              onChange={(e) => setBranchFilter(e.target.value)}
            />
            <select
              className="tl-select"
              style={{ width: 145 }}
              aria-label="Filtruj historię po werdykcie"
              value={verdictFilter}
              onChange={(e) => { setOffset(0); setVerdictFilter(e.target.value); }}
            >
              <option value="">Wszystkie wyniki</option>
              <option value="passed">Zaliczony</option>
              <option value="failed">Niezaliczony</option>
              <option value="incomplete">Niekompletny</option>
              <option value="infra_error">Błąd środowiska</option>
              <option value="timed_out">Przekroczono czas</option>
              <option value="cancelled">Anulowano</option>
            </select>
            <select
              className="tl-select tl-input--mono"
              style={{ width: 130 }}
              aria-label="Filtruj historię po torze obliczeniowym"
              value={laneFilter}
              onChange={(e) => { setOffset(0); setLaneFilter(e.target.value as ExecutionLane | ""); }}
            >
              <option value="">Wszystkie tory</option>
              <option value="fdm_cpu">FDM CPU</option>
              <option value="fdm_gpu">FDM GPU</option>
              <option value="fem_cpu">FEM CPU</option>
              <option value="fem_gpu">FEM GPU</option>
            </select>
            <label className="tl-inline-checkbox">
              <input
                type="checkbox"
                checked={includeDirty}
                onChange={(e) => { setOffset(0); setIncludeDirty(e.target.checked); }}
              />
              <span>Ze zmianami lokalnymi</span>
            </label>
            <button
              type="button"
              className="fm-button fm-button--secondary"
              style={{ minHeight: 30, paddingInline: 10, fontSize: 12 }}
              disabled={loading}
              onClick={refresh}
            >
              <RefreshCw size={12} className={loading ? "tl-spin" : undefined} aria-hidden="true" />
              <span>Odśwież</span>
            </button>
          </div>
        </div>

        <div className="tl-history-pages">
          <span role="status">
            {loading ? "Wczytywanie historii…" : page && total > 0
              ? `Próby ${page.offset + 1}–${page.offset + items.length} z ${total}`
              : null}
            <span className="tl-sr-only">{page ? ` Sortowanie według kolumny ${sortTitle}, ${sortDir === "asc" ? "rosnąco" : "malejąco"}.` : ""}</span>
          </span>
          <div className="tl-card-actions-row">
            <button type="button" className="fm-button fm-button--secondary"
              disabled={loading || offset === 0} onClick={() => setOffset(v => Math.max(0, v - PAGE_SIZE))}>
              Poprzednia
            </button>
            <button type="button" className="fm-button fm-button--secondary"
              disabled={loading || offset + items.length >= total} onClick={() => setOffset(v => v + PAGE_SIZE)}>
              Następna
            </button>
          </div>
        </div>

        <div aria-busy={loading}
            className="tl-table-region"
            tabIndex={0}
            role="region"
            aria-labelledby={captionId}
          >
            <table className="tl-table tl-sortable-table" data-testid="scenario-history-table">
              <caption id={captionId} className="tl-sr-only">
                Historia wyników scenariusza {props.scenarioId}. Nagłówki sortują wszystkie strony.
              </caption>
              <thead>
                <tr>
                  <th scope="col" style={{ width: 28 }}>
                    <span className="tl-sr-only">Szczegóły</span>
                  </th>
                  {SORT_COLUMNS.map((col) => {
                    const isSorted = sortKey === col.key;
                    return (
                      <th
                        key={col.key}
                        scope="col"
                        aria-sort={isSorted ? (sortDir === "asc" ? "ascending" : "descending") : undefined}
                      >
                        <button
                          type="button"
                          className="tl-sort-btn"
                          aria-description="Sortuj wszystkie strony"
                          onClick={() => toggleSort(col.key)}
                        >
                          <span>{col.label}</span>
                          {isSorted ? (
                            sortDir === "asc" ? (
                              <ArrowUp size={12} aria-hidden="true" />
                            ) : (
                              <ArrowDown size={12} aria-hidden="true" />
                            )
                          ) : (
                            <ArrowUpDown size={11} className="tl-sort-btn__idle" aria-hidden="true" />
                          )}
                        </button>
                      </th>
                    );
                  })}
                  <th scope="col">Akcje</th>
                </tr>
              </thead>
              <tbody>
                {error || !items.length ? (
                  <tr>
                    <td colSpan={9}>
                      {error ? (
                        <div className="tl-results-notice" role="alert">
                          <span>{error}</span>
                          <button type="button" className="fm-button fm-button--secondary" onClick={refresh}>
                            Spróbuj ponownie
                          </button>
                        </div>
                      ) : loading ? "Wczytywanie historii…" : "Brak prób spełniających wybrane kryteria."}
                    </td>
                  </tr>
                ) : null}
                {items.map((item) => {
                  const commitSha = item.executed_commit_sha ?? item.requested_commit_sha;
                  const expanded = expandedRunId === item.lab_run_id;
                  const hasDetails =
                    item.cases_total > 0 ||
                    item.missing_provenance_fields.length > 0 ||
                    item.commit_mismatch ||
                    Boolean(item.executed_source_snapshot_sha256);

                  return (
                    <Fragment key={item.lab_run_id}>
                      <tr>
                        <td>
                          {hasDetails ? (
                            <button
                              type="button"
                              className="tl-icon-btn"
                              aria-expanded={expanded}
                              aria-label={`${expanded ? "Zwiń" : "Rozwiń"} szczegóły próby ${item.lab_run_id}`}
                              onClick={() => setExpandedRunId(expanded ? null : item.lab_run_id)}
                            >
                              {expanded ? <ChevronDown size={13} aria-hidden="true" /> : <ChevronRight size={13} aria-hidden="true" />}
                            </button>
                          ) : null}
                        </td>
                        <td style={{ fontFamily: "var(--fm-font-mono)", whiteSpace: "nowrap" }}>
                          <div>{formatUtcDateTime(item.created_at)}</div>
                          <div className="tl-result-detail">
                            {item.lab_run_id}
                          </div>
                        </td>
                        <td>
                          <div style={{ display: "flex", alignItems: "center", gap: 5, flexWrap: "wrap" }}>
                            {!item.executed_commit_sha && commitSha && (
                              <span className="tl-pill tl-pill--warn">Żądany SHA</span>
                            )}
                            <code style={{ fontWeight: 600 }} title={commitSha ?? undefined}>{formatCheckoutGroupBadge(commitSha)}</code>
                            {item.requested_ref ? (
                              <span className="tl-pill tl-pill--mono">{item.requested_ref}</span>
                            ) : item.target_checkout ? (
                              <span className="tl-pill tl-pill--mono">{item.target_checkout}</span>
                            ) : null}
                            {item.external_pr_number ? (
                              <span className="tl-pill tl-pill--ui">PR #{item.external_pr_number}</span>
                            ) : null}
                            {item.target_dirty || item.executed_worktree_state === "dirty" ? (
                              <span className="tl-pill tl-pill--warn">Zmiany lokalne</span>
                            ) : null}
                            {item.commit_mismatch ? (
                              <span
                                className="tl-pill tl-pill--danger"
                                title={`Żądano ${shortSha(item.requested_commit_sha)}, wykonano ${shortSha(item.executed_commit_sha)}`}
                              >
                                Inny SHA
                              </span>
                            ) : null}
                          </div>
                        </td>
                        <td>
                          <div style={{ display: "flex", alignItems: "center", gap: 5, flexWrap: "wrap" }}>
                            {item.environment_id === "env-mumax3-oracle" ||
                            (item.requested_profile ?? "").toLowerCase().includes("mumax3") ? (
                              <span className="tl-pill tl-pill--warn">
                                Wzorzec MuMax3
                              </span>
                            ) : item.resolved_lane ? (
                              <span className="tl-pill tl-pill--solver">
                                {laneLabel(item.resolved_lane)}
                              </span>
                            ) : (
                              <span style={{ fontFamily: "var(--fm-font-mono)" }}>
                                {item.environment_id}
                              </span>
                            )}
                            {item.provenance_completeness === "incomplete_snapshot" ? (
                              <span
                                className="tl-pill tl-pill--warn"
                                title="Raport nie zawiera wszystkich danych o użytym kodzie."
                              >
                                Niepełna migawka
                              </span>
                            ) : item.provenance_completeness === "legacy" ? (
                              <span
                                className="tl-pill"
                                title="Raport sprzed wprowadzenia pełnego zapisu pochodzenia wyników."
                              >
                                Starszy raport
                              </span>
                            ) : null}
                          </div>
                          {item.executed_built_at_utc ? (
                            <div className="tl-result-detail">
                              Kompilacja {formatUtcDateTime(item.executed_built_at_utc)}
                            </div>
                          ) : null}
                        </td>
                        <td style={{ fontFamily: "var(--fm-font-mono)" }}>
                          {item.version_id}
                        </td>
                        <td>
                          {item.external_job_url && item.external_job_url.startsWith("https://") ? (
                            <a
                              href={item.external_job_url}
                              target="_blank"
                              rel="noopener noreferrer"
                              className="tl-external-link"
                            >
                              <span>
                                {item.external_source === "github_actions" ? "GitHub Actions" : item.external_source ?? "CI"}
                                {item.external_run_attempt && item.external_run_attempt > 1
                                  ? ` #${item.external_run_attempt}`
                                  : ""}
                              </span>
                              <ExternalLink size={11} aria-hidden="true" />
                            </a>
                          ) : (
                            <span className="tl-pill">{item.external_source ?? SOURCE_LABELS[item.trigger_source]}</span>
                          )}
                          <div className="tl-result-detail">{item.requested_by}</div>
                          <div className="tl-result-detail">{item.host_node_id ?? item.machine_id}</div>
                          {item.gpu_model || item.gpu_uuid ? (
                            <div
                              style={{ color: "var(--fm-text-muted)", fontFamily: "var(--fm-font-mono)" }}
                              title={item.gpu_uuid ?? undefined}
                            >
                              {item.gpu_model ?? "GPU"} ({item.gpu_uuid ?? "—"})
                            </div>
                          ) : null}
                        </td>
                        <td>
                          <span className={`tl-pill ${verdictPillClass(item.verdict)}`}>
                            {verdictLabelPl(item.verdict, item.status)}
                          </span>
                          <div style={{ color: "var(--fm-text-muted)", marginTop: 2 }}>
                            {item.cases_total > 0
                              ? `Błędne przypadki ${item.cases_failed}/${item.cases_total}`
                              : item.assertions_total > 0
                                ? `Niespełnione asercje ${item.assertions_failed}/${item.assertions_total}`
                                : null}
                          </div>
                        </td>
                        <td style={{ fontFamily: "var(--fm-font-mono)", whiteSpace: "nowrap" }}>
                          {formatDurationMs(item.duration_ms)}
                        </td>
                        <td>
                          <div style={{ display: "flex", gap: 4, flexWrap: "nowrap" }}>
                            <button
                              type="button"
                              className="fm-button fm-button--secondary"
                              style={{ minHeight: 30, paddingInline: 8 }}
                              aria-label={`Otwórz próbę ${item.lab_run_id}`}
                              onClick={() => props.onOpenRun(item.lab_run_id)}
                            >
                              Otwórz
                            </button>
                            {!readOnly && commitSha ? (
                              <button
                                type="button"
                                className="fm-button fm-button--ghost"
                                style={{ minHeight: 30, paddingInline: 6 }}
                                disabled={props.busy}
                                aria-label={`Powtórz próbę ${item.lab_run_id} na rewizji ${commitSha}`}
                                onClick={() => props.onRepeatRun(item.lab_run_id)}
                              >
                                <RotateCcw size={11} aria-hidden="true" />
                                <span>Powtórz</span>
                              </button>
                            ) : null}
                          </div>
                        </td>
                      </tr>

                      {expanded ? (
                        <tr className="tl-history-detail-row">
                          <td colSpan={9}>
                            <div className="tl-history-detail-box">
                              {item.commit_mismatch ? (
                                <div className="tl-alert" style={{ marginBottom: 8 }}>
                                  Żądano SHA <code>{item.requested_commit_sha ?? "—"}</code>, a wykonawca uruchomił{" "}
                                  <code>{item.executed_commit_sha ?? "—"}</code>.
                                </div>
                              ) : null}
                              {item.executed_source_snapshot_sha256 ? (
                                <div style={{ marginBottom: 6 }}>
                                  Migawka źródeł (SHA-256){" "}
                                  <code>{item.executed_source_snapshot_sha256}</code>
                                </div>
                              ) : null}
                              {item.missing_provenance_fields.length > 0 ? (
                                <div style={{ color: "var(--fm-warning-text)", marginBottom: 6 }}>
                                  Brakujące pola raportu{" "}
                                  <code>{item.missing_provenance_fields.join(", ")}</code>
                                </div>
                              ) : null}
                              {item.cases_total > 0 ? <HistoryAttemptCases item={item} /> : null}
                            </div>
                          </td>
                        </tr>
                      ) : null}
                    </Fragment>
                  );
                })}
              </tbody>
            </table>
          </div>
      </div>
    </div>
  );
}

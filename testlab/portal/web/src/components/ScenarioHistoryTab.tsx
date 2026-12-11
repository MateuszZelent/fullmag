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
import { Fragment, useCallback, useEffect, useId, useMemo, useRef, useState } from "react";

import type {
  AttemptTestCaseRecord,
  ExecutionLane,
  ScenarioHistoryItem,
  ScenarioRegressionSummary,
} from "@testlab/contracts";
import { testlabApi } from "../api/client";
import {
  formatDurationMs,
  formatUtcDateTime,
  laneLabel,
  shortSha,
  sortScenarioHistory,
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
  readonly onRepeatCommit: (commitSha: string, versionId?: string) => void;
  readonly onRunCurrentBranch: () => void;
}

const SORT_COLUMNS: readonly {
  readonly key: HistorySortKey;
  readonly label: string;
}[] = [
  { key: "created_at", label: "Data (UTC)" },
  { key: "commit", label: "Kompilacja / SHA" },
  { key: "lane", label: "Tor / Build" },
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

export function ScenarioHistoryTab(props: ScenarioHistoryTabProps) {
  const [items, setItems] = useState<readonly ScenarioHistoryItem[]>([]);
  const [total, setTotal] = useState(0);
  const [summary, setSummary] = useState<ScenarioRegressionSummary | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  // Filters
  const [branchFilter, setBranchFilter] = useState("");
  const [debouncedBranch, setDebouncedBranch] = useState("");
  const [verdictFilter, setVerdictFilter] = useState("");
  const [laneFilter, setLaneFilter] = useState<ExecutionLane | "">("");
  const [includeDirty, setIncludeDirty] = useState(true);
  const reqSeqRef = useRef(0);

  useEffect(() => {
    const timer = setTimeout(() => setDebouncedBranch(branchFilter.trim()), 250);
    return () => clearTimeout(timer);
  }, [branchFilter]);

  // Sorting state (Modern Web Guidance sortable table pattern)
  const [sortKey, setSortKey] = useState<HistorySortKey>("created_at");
  const [sortDir, setSortDir] = useState<SortDirection>("desc");
  const [sortAnnouncement, setSortAnnouncement] = useState("");

  // Expandable details cache (cases[] per run)
  const [expandedRunId, setExpandedRunId] = useState<string | null>(null);
  const [casesByRunId, setCasesByRunId] = useState<Record<string, readonly AttemptTestCaseRecord[]>>({});

  const captionId = useId();

  const loadData = useCallback(async () => {
    const seq = ++reqSeqRef.current;
    setLoading(true);
    setError(null);
    try {
      const [histRes, sumRes] = await Promise.all([
        testlabApi.getScenarioHistory(props.scenarioId, {
          branch: debouncedBranch || undefined,
          verdict: verdictFilter || undefined,
          lane: laneFilter || undefined,
          include_dirty: includeDirty,
          limit: 100,
        }),
        testlabApi.getScenarioRegressionSummary(props.scenarioId, {
          branch: debouncedBranch || undefined,
          lane: laneFilter || undefined,
        }),
      ]);
      if (seq !== reqSeqRef.current) return;
      setItems(histRes.items);
      setTotal(histRes.total);
      setSummary(sumRes);
    } catch (err) {
      if (seq !== reqSeqRef.current) return;
      setError(
        err instanceof Error ? err.message : "Nie udało się wczytać historii uruchomień.",
      );
    } finally {
      if (seq === reqSeqRef.current) {
        setLoading(false);
      }
    }
  }, [debouncedBranch, includeDirty, laneFilter, props.scenarioId, verdictFilter]);

  useEffect(() => {
    void loadData();
  }, [loadData, props.refreshNonce]);

  const sortedItems = useMemo(
    () => sortScenarioHistory(items, sortKey, sortDir),
    [items, sortDir, sortKey],
  );

  const toggleSort = (colKey: HistorySortKey, colLabel: string) => {
    const nextDir: SortDirection =
      sortKey === colKey ? (sortDir === "asc" ? "desc" : "asc") : colKey === "created_at" ? "desc" : "asc";
    setSortKey(colKey);
    setSortDir(nextDir);
    setSortAnnouncement(
      `Posortowano według kolumny „${colLabel}” ${nextDir === "asc" ? "rosnąco" : "malejąco"}.`,
    );
  };

  const toggleExpandRun = async (item: ScenarioHistoryItem) => {
    if (expandedRunId === item.lab_run_id) {
      setExpandedRunId(null);
      return;
    }
    setExpandedRunId(item.lab_run_id);
    if (item.cases_total > 0 && !casesByRunId[item.lab_run_id]) {
      try {
        const fullRun = await testlabApi.getRun(item.lab_run_id);
        const lastAttempt = fullRun.attempts[fullRun.attempts.length - 1];
        if (lastAttempt?.cases) {
          setCasesByRunId((prev) => ({ ...prev, [item.lab_run_id]: lastAttempt.cases ?? [] }));
        }
      } catch {
        // Leave empty on transient failure.
      }
    }
  };

  const repeatTargetSha =
    summary?.first_failure?.executed_commit_sha ??
    summary?.first_failure?.requested_commit_sha ??
    summary?.latest_run?.executed_commit_sha ??
    summary?.latest_run?.requested_commit_sha ??
    null;

  const repeatTargetVersion =
    summary?.first_failure?.version_id ?? summary?.latest_run?.version_id;

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 12 }} data-testid="scenario-history-tab">
      {/* Golden Acceptance Criterion: Regression Summary Callout */}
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
                  ? "Wykryto regresję względem ostatniej porównywalnej kompilacji"
                  : summary.state === "initial_failure"
                    ? "Porażka bez wcześniejszej porównywalnej kompilacji PASS"
                    : summary.state === "passing"
                      ? "Ostatnia porównywalna kompilacja zaliczona"
                      : "Brak porównywalnych czystych uruchomień w historii"}
              </h3>
              {summary.scenario_version_changed ? (
                <span className="tl-pill tl-pill--warn">
                  <AlertTriangle size={11} aria-hidden="true" />
                  Zmieniła się definicja scenariusza
                </span>
              ) : null}
            </div>

            <div className="tl-card-actions-row">
              {repeatTargetSha ? (
                <button
                  type="button"
                  className="fm-button fm-button--secondary"
                  style={{ minHeight: 28, paddingInline: 10, fontSize: 12 }}
                  disabled={props.busy}
                  onClick={() => props.onRepeatCommit(repeatTargetSha, repeatTargetVersion)}
                  data-testid="history-repeat-commit-btn"
                >
                  <RotateCcw size={12} aria-hidden="true" />
                  <span>Powtórz tę kompilację ({shortSha(repeatTargetSha)})</span>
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
            </div>
          </div>

          <div className="tl-regression-grid">
            <div className="tl-fact-tile">
              <span className="tl-fact-tile__label">Ostatnia porównywalna kompilacja PASS</span>
              {summary.last_comparable_pass ? (
                <div className="tl-regression-tile-body">
                  <code>
                    {shortSha(
                      summary.last_comparable_pass.executed_commit_sha ??
                        summary.last_comparable_pass.requested_commit_sha,
                    )}
                  </code>
                  <span>· {summary.last_comparable_pass.version_id}</span>
                  <span>
                    · {formatUtcDateTime(summary.last_comparable_pass.executed_built_at_utc ?? summary.last_comparable_pass.created_at)}
                  </span>
                  {summary.last_comparable_pass.resolved_lane ? (
                    <span className="tl-pill tl-pill--mono">
                      {laneLabel(summary.last_comparable_pass.resolved_lane)}
                    </span>
                  ) : null}
                </div>
              ) : (
                <span className="tl-fact-tile__value" style={{ color: "var(--fm-text-muted)" }}>
                  Brak wcześniejszego PASS
                </span>
              )}
            </div>

            <div className="tl-fact-tile">
              <span className="tl-fact-tile__label">Pierwsza kompilacja FAIL</span>
              {summary.first_failure ? (
                <div className="tl-regression-tile-body">
                  <code>
                    {shortSha(
                      summary.first_failure.executed_commit_sha ??
                        summary.first_failure.requested_commit_sha,
                    )}
                  </code>
                  <span>· {summary.first_failure.version_id}</span>
                  <span>
                    · {formatUtcDateTime(summary.first_failure.executed_built_at_utc ?? summary.first_failure.created_at)}
                  </span>
                  <span className="tl-pill tl-pill--danger">
                    {verdictLabelPl(summary.first_failure.verdict)}
                  </span>
                </div>
              ) : (
                <span className="tl-fact-tile__value" style={{ color: "var(--fm-text-muted)" }}>
                  Brak porażki po ostatnim PASS
                </span>
              )}
            </div>
          </div>

          {summary.changed_assertions.length > 0 ? (
            <div className="tl-diff-detail-block" data-testid="changed-assertions-list">
              <div className="tl-section-kicker" style={{ marginBottom: 4 }}>
                Asercje, które zmieniły wynik ({summary.changed_assertions.length})
              </div>
              <div className="tl-table-wrap">
                <table className="tl-table">
                  <thead>
                    <tr>
                      <th scope="col">Asercja</th>
                      <th scope="col">Rodzaj</th>
                      <th scope="col">Poprzedni PASS</th>
                      <th scope="col">Aktualny FAIL</th>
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
                Przypadki testowe, które zawiodły ({summary.changed_cases.length})
              </div>
              <ul className="tl-changed-cases-ul">
                {summary.changed_cases.map((cc) => (
                  <li key={`${cc.suite_name ?? ""}:${cc.name}`}>
                    <code>{cc.suite_name ? `${cc.suite_name}::${cc.name}` : cc.name}</code>
                    {" — "}
                    <span className="tl-pill tl-pill--danger">{cc.fail_status}</span>
                    {cc.pass_status ? (
                      <span style={{ color: "var(--fm-text-muted)", marginLeft: 6 }}>
                        (poprzednio: {cc.pass_status})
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
              Historia wyników dla <code>{props.scenarioId}</code> ({total})
            </h3>
            <p className="tl-surface-card__subtitle" style={{ marginTop: 2 }}>
              Starsze raporty bez pełnej tożsamości kompilacji mają jawne oznaczenie <code>LEGACY</code> lub{" "}
              <code>NIEPEŁNY SNAPSHOT</code>.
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
              onChange={(e) => setVerdictFilter(e.target.value)}
            >
              <option value="">Wszystkie wyniki</option>
              <option value="passed">Zaliczony</option>
              <option value="failed">Niezaliczony</option>
              <option value="incomplete">Niekompletny</option>
              <option value="infra_error">Błąd środowiska</option>
              <option value="timed_out">Przekroczono czas</option>
            </select>
            <select
              className="tl-select tl-input--mono"
              style={{ width: 130 }}
              aria-label="Filtruj historię po torze obliczeniowym"
              value={laneFilter}
              onChange={(e) => setLaneFilter(e.target.value as ExecutionLane | "")}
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
                onChange={(e) => setIncludeDirty(e.target.checked)}
              />
              <span>Pokaż DIRTY</span>
            </label>
            <button
              type="button"
              className="fm-button fm-button--secondary"
              style={{ minHeight: 30, paddingInline: 10, fontSize: 12 }}
              disabled={loading}
              onClick={() => void loadData()}
            >
              <RefreshCw size={12} className={loading ? "tl-spin" : undefined} aria-hidden="true" />
              <span>Odśwież</span>
            </button>
          </div>
        </div>

        {error ? (
          <div className="tl-alert" role="alert" style={{ marginBottom: 10 }}>
            {error}
          </div>
        ) : null}

        {/* Single polite live region for sortable column announcements */}
        <div role="status" aria-live="polite" className="tl-sr-only">
          {sortAnnouncement}
        </div>

        {loading && items.length === 0 ? (
          <p style={{ margin: 0, fontSize: 12, color: "var(--fm-text-muted)" }}>
            Wczytywanie historii uruchomień…
          </p>
        ) : sortedItems.length === 0 ? (
          <p style={{ margin: 0, fontSize: 12, color: "var(--fm-text-muted)" }}>
            Brak zarejestrowanych wykonań dla wybranych filtrów. Użyj paska rewizji powyżej, aby uruchomić test.
          </p>
        ) : (
          <div
            className="tl-table-region"
            tabIndex={0}
            role="region"
            aria-labelledby={captionId}
          >
            <table className="tl-table tl-sortable-table" data-testid="scenario-history-table">
              <caption id={captionId} className="tl-sr-only">
                Historia wyników scenariusza {props.scenarioId} z możliwością sortowania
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
                          aria-description="Możliwość sortowania"
                          onClick={() => toggleSort(col.key, col.label)}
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
                {sortedItems.map((item) => {
                  const commitSha = item.executed_commit_sha ?? item.requested_commit_sha;
                  const expanded = expandedRunId === item.lab_run_id;
                  const hasDetails =
                    item.cases_total > 0 ||
                    item.missing_provenance_fields.length > 0 ||
                    item.commit_mismatch ||
                    Boolean(item.executed_source_snapshot_sha256);
                  const loadedCases = casesByRunId[item.lab_run_id] ?? [];

                  return (
                    <Fragment key={item.lab_run_id}>
                      <tr>
                        <td>
                          {hasDetails ? (
                            <button
                              type="button"
                              className="tl-icon-btn"
                              aria-expanded={expanded}
                              aria-label={expanded ? "Zwiń szczegóły próby" : "Rozwiń szczegóły próby"}
                              onClick={() => void toggleExpandRun(item)}
                            >
                              {expanded ? <ChevronDown size={13} aria-hidden="true" /> : <ChevronRight size={13} aria-hidden="true" />}
                            </button>
                          ) : null}
                        </td>
                        <td style={{ fontFamily: "var(--fm-font-mono)", fontSize: 11, whiteSpace: "nowrap" }}>
                          <div>{formatUtcDateTime(item.created_at)}</div>
                          <div style={{ color: "var(--fm-text-muted)", fontSize: 10 }}>
                            {item.lab_run_id}
                          </div>
                        </td>
                        <td>
                          <div style={{ display: "flex", alignItems: "center", gap: 5, flexWrap: "wrap" }}>
                            <code style={{ fontWeight: 600 }}>{shortSha(commitSha)}</code>
                            {item.requested_ref ? (
                              <span className="tl-pill tl-pill--mono">{item.requested_ref}</span>
                            ) : item.target_checkout ? (
                              <span className="tl-pill tl-pill--mono">{item.target_checkout}</span>
                            ) : null}
                            {item.external_pr_number ? (
                              <span className="tl-pill tl-pill--ui">PR #{item.external_pr_number}</span>
                            ) : null}
                            {item.target_dirty || item.executed_worktree_state === "dirty" ? (
                              <span className="tl-pill tl-pill--warn">DIRTY</span>
                            ) : null}
                            {item.commit_mismatch ? (
                              <span
                                className="tl-pill tl-pill--danger"
                                title={`Żądano ${shortSha(item.requested_commit_sha)}, wykonano ${shortSha(item.executed_commit_sha)}`}
                              >
                                SHA MISMATCH
                              </span>
                            ) : null}
                          </div>
                        </td>
                        <td>
                          <div style={{ display: "flex", alignItems: "center", gap: 5, flexWrap: "wrap" }}>
                            {item.environment_id === "env-mumax3-oracle" ||
                            (item.requested_profile ?? "").toLowerCase().includes("mumax3") ? (
                              <span className="tl-pill tl-pill--warn">
                                MuMax3 Oracle (CUDA FP32)
                              </span>
                            ) : item.resolved_lane ? (
                              <span className="tl-pill tl-pill--solver">
                                {laneLabel(item.resolved_lane)}
                              </span>
                            ) : (
                              <span style={{ fontFamily: "var(--fm-font-mono)", fontSize: 11 }}>
                                {item.environment_id}
                              </span>
                            )}
                            {item.provenance_completeness === "incomplete_snapshot" ? (
                              <span
                                className="tl-pill tl-pill--warn"
                                title="Skrót migawki źródeł (source_snapshot_sha256) ma wartość unknown lub brakuje pól proweniencji."
                              >
                                NIEPEŁNY SNAPSHOT
                              </span>
                            ) : item.provenance_completeness === "legacy" ? (
                              <span
                                className="tl-pill"
                                title="Starszy raport sprzed pełnego kontraktu proweniencji FullMagValid v2."
                              >
                                LEGACY
                              </span>
                            ) : null}
                          </div>
                          {item.executed_built_at_utc ? (
                            <div style={{ fontSize: 10, color: "var(--fm-text-muted)", fontFamily: "var(--fm-font-mono)" }}>
                              build: {formatUtcDateTime(item.executed_built_at_utc)}
                            </div>
                          ) : null}
                        </td>
                        <td style={{ fontFamily: "var(--fm-font-mono)", fontSize: 11 }}>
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
                            <span className="tl-pill">{item.external_source ?? item.trigger_source}</span>
                          )}
                          <div style={{ fontSize: 10, color: "var(--fm-text-muted)" }}>
                            {item.requested_by}
                            {item.host_node_id || item.machine_id
                              ? ` · ${item.host_node_id ?? item.machine_id}`
                              : ""}
                          </div>
                          {item.gpu_model || item.gpu_uuid ? (
                            <div
                              style={{ fontSize: 10, color: "var(--fm-text-muted)", fontFamily: "var(--fm-font-mono)" }}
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
                          <div style={{ fontSize: 10, color: "var(--fm-text-muted)", marginTop: 2 }}>
                            {item.cases_total > 0
                              ? `przypadki: ${item.cases_total - item.cases_failed}/${item.cases_total}`
                              : item.assertions_total > 0
                                ? `asercje: ${item.assertions_total - item.assertions_failed}/${item.assertions_total}`
                                : null}
                          </div>
                        </td>
                        <td style={{ fontFamily: "var(--fm-font-mono)", fontSize: 11, whiteSpace: "nowrap" }}>
                          {formatDurationMs(item.duration_ms)}
                        </td>
                        <td>
                          <div style={{ display: "flex", gap: 4, flexWrap: "nowrap" }}>
                            <button
                              type="button"
                              className="fm-button fm-button--secondary"
                              style={{ minHeight: 24, paddingInline: 8, fontSize: 11 }}
                              onClick={() => props.onOpenRun(item.lab_run_id)}
                            >
                              Otwórz
                            </button>
                            {commitSha ? (
                              <button
                                type="button"
                                className="fm-button fm-button--ghost"
                                style={{ minHeight: 24, paddingInline: 6, fontSize: 11 }}
                                disabled={props.busy}
                                title={`Powtórz dokładnie kompilację ${commitSha}`}
                                onClick={() => props.onRepeatCommit(commitSha, item.version_id)}
                              >
                                <RotateCcw size={11} aria-hidden="true" />
                                <span>SHA</span>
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
                                  Rozbieżność SHA: zamówiono <code>{item.requested_commit_sha ?? "—"}</code>, a wykonawca uruchomił{" "}
                                  <code>{item.executed_commit_sha ?? "—"}</code>.
                                </div>
                              ) : null}
                              {item.executed_source_snapshot_sha256 ? (
                                <div style={{ fontSize: 11, marginBottom: 6 }}>
                                  Migawka źródeł (SHA-256):{" "}
                                  <code>{item.executed_source_snapshot_sha256}</code>
                                </div>
                              ) : null}
                              {item.missing_provenance_fields.length > 0 ? (
                                <div style={{ fontSize: 11, color: "var(--fm-warning-text)", marginBottom: 6 }}>
                                  Brakujące pola proweniencji:{" "}
                                  <code>{item.missing_provenance_fields.join(", ")}</code>
                                </div>
                              ) : null}
                              {loadedCases.length > 0 ? (
                                <div>
                                  <div className="tl-section-kicker" style={{ marginBottom: 4 }}>
                                    Przypadki testowe ({loadedCases.length})
                                  </div>
                                  <div className="tl-cases-mini-grid">
                                    {loadedCases.map((tc) => (
                                      <div key={tc.case_id} className="tl-case-chip">
                                        <span
                                          className={`tl-pill ${
                                            tc.status === "passed"
                                              ? "tl-pill--ok"
                                              : tc.status === "skipped"
                                                ? "tl-pill--warn"
                                                : "tl-pill--danger"
                                          }`}
                                        >
                                          {tc.status}
                                        </span>
                                        <code>{tc.suite_name ? `${tc.suite_name}::${tc.name}` : tc.name}</code>
                                        {tc.duration_ms !== null ? (
                                          <span style={{ color: "var(--fm-text-muted)", fontSize: 10 }}>
                                            {formatDurationMs(tc.duration_ms)}
                                          </span>
                                        ) : null}
                                        {tc.message ? (
                                          <span style={{ color: "var(--fm-danger-text)", fontSize: 11 }}>
                                            — {tc.message}
                                          </span>
                                        ) : null}
                                      </div>
                                    ))}
                                  </div>
                                </div>
                              ) : item.cases_total > 0 ? (
                                <span style={{ fontSize: 11, color: "var(--fm-text-muted)" }}>
                                  Wczytywanie listy przypadków testowych…
                                </span>
                              ) : null}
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
        )}
      </div>
    </div>
  );
}

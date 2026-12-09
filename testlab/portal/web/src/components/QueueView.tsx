import { ExternalLink, GitBranch, RefreshCw, RotateCcw, Square } from "lucide-react";
import { useState } from "react";

import type { LabRunRecord, ScenarioMode, Verdict } from "@testlab/contracts";

import { RunPipelineView } from "./RunPipelineView";

export interface QueueViewProps {
  readonly runs: readonly LabRunRecord[];
  readonly selectedRunId: string | null;
  readonly onSelectRun: (runId: string) => void;
  readonly onCancelRun: (runId: string) => void;
  readonly onRerunRun?: (run: LabRunRecord) => void;
  readonly rerunBusy?: boolean;
  readonly onRunUpdated: (run: LabRunRecord) => void;
  readonly onRefresh: () => void;
}

function verdictLabel(verdict: Verdict | null): string {
  switch (verdict) {
    case "passed":
      return "Zaliczony";
    case "failed":
      return "Niezaliczony";
    case "incomplete":
      return "Niekompletny";
    case "timed_out":
      return "Przekroczono czas";
    case "infra_error":
      return "Błąd środowiska";
    case "cancelled":
      return "Anulowano";
    default:
      return "—";
  }
}

function verdictPillClass(verdict: Verdict | null): string {
  if (verdict === "passed") return "tl-pill--ok";
  if (verdict === "failed" || verdict === "infra_error" || verdict === "timed_out") {
    return "tl-pill--danger";
  }
  if (verdict === "incomplete" || verdict === "cancelled") return "tl-pill--warn";
  return "";
}

export function QueueView(props: QueueViewProps) {
  const [modeFilter, setModeFilter] = useState<"all" | ScenarioMode>("all");

  const filtered = props.runs.filter((run) =>
    modeFilter === "all" ? true : run.mode === modeFilter,
  );
  const selectedRun =
    filtered.find((r) => r.lab_run_id === props.selectedRunId) ??
    props.runs.find((r) => r.lab_run_id === props.selectedRunId) ??
    filtered[0] ??
    null;

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 14 }}>
      {selectedRun ? (
        <RunPipelineView
          key={selectedRun.lab_run_id}
          run={selectedRun}
          onCancelRun={props.onCancelRun}
          onRerun={props.onRerunRun}
          rerunBusy={props.rerunBusy}
          onRunUpdated={props.onRunUpdated}
        />
      ) : null}

      <div className="tl-surface-card" data-testid="queue-view">
        <div className="tl-surface-card__header">
          <div>
            <h2 className="tl-surface-card__title">Trwała kolejka i historia uruchomień</h2>
            <p className="tl-surface-card__subtitle">
              Aktualizacja na żywo przez SSE. Kliknij dowolny wiersz, aby otworzyć pipeline etapów, podgląd Playwright i logi próby.
            </p>
          </div>

          <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
            <select
              className="tl-select"
              style={{ width: 190 }}
              aria-label="Filtruj kolejkę po trybie"
              value={modeFilter}
              onChange={(e) => setModeFilter(e.target.value as "all" | ScenarioMode)}
            >
              <option value="all">Wszystkie tryby</option>
              <option value="solver_headless">Solvery bez UI</option>
              <option value="ui">UI i solvery przez UI</option>
            </select>
            <button
              type="button"
              className="fm-button fm-button--secondary"
              style={{ paddingInline: 10 }}
              onClick={props.onRefresh}
            >
              <RefreshCw size={13} aria-hidden="true" />
              <span>Odśwież</span>
            </button>
          </div>
        </div>

        {filtered.length === 0 ? (
          <p style={{ margin: 0, color: "var(--fm-text-muted)", fontSize: 13 }}>
            Brak uruchomień spełniających filtr. Otwórz kartę scenariusza i kliknij „Dodaj do kolejki (RUN)”.
          </p>
        ) : (
          <div style={{ overflowX: "auto" }}>
            <table className="tl-table">
            <thead>
              <tr>
                <th>lab_run_id</th>
                <th>Wersja scenariusza</th>
                <th>Tryb / Zakres</th>
                <th>Środowisko / Checkout</th>
                <th>Stan</th>
                <th>Werdykt</th>
                <th>Próba / powód oczekiwania</th>
                <th>Akcja</th>
              </tr>
            </thead>
            <tbody>
              {filtered.map((run) => {
                const attempt = run.attempts[run.attempts.length - 1];
                const cancelable = run.status === "queued" || run.status === "running";
                return (
                  <tr
                    key={run.lab_run_id}
                    style={{
                      cursor: "pointer",
                      background:
                        selectedRun?.lab_run_id === run.lab_run_id ? "var(--fm-bg-selected)" : undefined,
                    }}
                    onClick={() => props.onSelectRun(run.lab_run_id)}
                  >
                    <td style={{ fontFamily: "var(--fm-font-mono)", fontWeight: 600 }}>
                      {run.lab_run_id}
                    </td>
                    <td style={{ fontFamily: "var(--fm-font-mono)" }}>{run.version_id}</td>
                    <td>
                      <span
                        className={`tl-pill ${
                          run.mode === "solver_headless" ? "tl-pill--solver" : "tl-pill--ui"
                        }`}
                      >
                        {run.mode === "solver_headless"
                          ? "solver_headless"
                          : `ui · ${run.ui_scope}`}
                      </span>
                    </td>
                    <td style={{ fontFamily: "var(--fm-font-mono)", fontSize: 11 }}>
                      <div>{run.environment_id}</div>
                      {run.target_checkout ? (
                        <div style={{ color: "var(--fm-accent-text)", marginTop: 2, display: "flex", alignItems: "center", gap: 4, flexWrap: "wrap" }}>
                          <span>
                            <GitBranch size={10} style={{ verticalAlign: "-1px", marginRight: 3 }} />
                            {run.target_checkout}
                          </span>
                          {run.target_dirty ? (
                            <span className="tl-pill tl-pill--warn" style={{ fontSize: 10, padding: "1px 5px" }}>
                              DIRTY
                            </span>
                          ) : null}
                        </div>
                      ) : null}
                    </td>
                    <td>
                      <span
                        className={`tl-pill ${
                          run.status === "completed"
                            ? "tl-pill--ok"
                            : run.status === "queued" || run.status === "running"
                              ? "tl-pill--warn"
                              : run.status === "cancelled"
                                ? "tl-pill--danger"
                                : ""
                        }`}
                      >
                        {run.status}
                      </span>
                    </td>
                    <td>
                      <div style={{ display: "flex", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
                        <span className={`tl-pill ${verdictPillClass(run.verdict)}`}>
                          {verdictLabel(run.verdict)}
                        </span>
                        {run.github_issue_number && run.github_issue_url?.startsWith("https://github.com/") ? (
                          <a
                            href={run.github_issue_url}
                            target="_blank"
                            rel="noreferrer"
                            className="tl-pill tl-pill--mono"
                            style={{ textDecoration: "none", display: "inline-flex", alignItems: "center", gap: 3, fontSize: 10 }}
                            onClick={(e) => e.stopPropagation()}
                            title={`Otwórz zgłoszenie GitHub #${run.github_issue_number}`}
                          >
                            <span>#{run.github_issue_number}</span>
                            <ExternalLink size={10} aria-hidden="true" />
                          </a>
                        ) : null}
                      </div>
                    </td>
                    <td>
                      <div style={{ fontFamily: "var(--fm-font-mono)", fontSize: 11 }}>
                        {attempt?.attempt_id ?? "—"}
                      </div>
                      {attempt?.wait_reason ? (
                        <div style={{ color: "var(--fm-text-muted)", fontSize: 11, marginTop: 2 }}>
                          {attempt.wait_reason}
                        </div>
                      ) : null}
                    </td>
                    <td>
                      {cancelable ? (
                        <button
                          type="button"
                          className="fm-button fm-button--danger"
                          style={{ minHeight: 24, paddingInline: 8, fontSize: 11 }}
                          onClick={(e) => {
                            e.stopPropagation();
                            props.onCancelRun(run.lab_run_id);
                          }}
                        >
                          <Square size={11} aria-hidden="true" />
                          <span>Anuluj</span>
                        </button>
                      ) : props.onRerunRun ? (
                        <button
                          type="button"
                          className="fm-button fm-button--secondary"
                          style={{ minHeight: 24, paddingInline: 8, fontSize: 11 }}
                          disabled={props.rerunBusy}
                          onClick={(e) => {
                            e.stopPropagation();
                            props.onRerunRun?.(run);
                          }}
                          title="Uruchom ponownie ten test"
                        >
                          <RotateCcw size={11} aria-hidden="true" />
                          <span>Ponów</span>
                        </button>
                      ) : (
                        "—"
                      )}
                    </td>
                  </tr>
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

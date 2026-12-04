import { RefreshCw, Square } from "lucide-react";
import { useState } from "react";

import type { LabRunRecord, ScenarioMode } from "@testlab/contracts";

export interface QueueViewProps {
  readonly runs: readonly LabRunRecord[];
  readonly selectedRunId: string | null;
  readonly onSelectRun: (runId: string) => void;
  readonly onCancelRun: (runId: string) => void;
  readonly onRefresh: () => void;
}

export function QueueView(props: QueueViewProps) {
  const [modeFilter, setModeFilter] = useState<"all" | ScenarioMode>("all");

  const filtered = props.runs.filter((run) =>
    modeFilter === "all" ? true : run.mode === modeFilter,
  );

  return (
    <div className="tl-surface-card" data-testid="queue-view">
      <div className="tl-surface-card__header">
        <div>
          <h2 className="tl-surface-card__title">Trwała kolejka i historia uruchomień</h2>
          <p className="tl-surface-card__subtitle">
            Wszystkie zlecenia RUN, przypięte wersje scenariuszy, rezerwacje zasobów i próby przetrwają restart kontenera <code>portal</code>.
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
        <table className="tl-table">
          <thead>
            <tr>
              <th>lab_run_id</th>
              <th>Wersja scenariusza</th>
              <th>Tryb / Zakres</th>
              <th>Środowisko</th>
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
                      props.selectedRunId === run.lab_run_id ? "var(--fm-bg-selected)" : undefined,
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
                  <td style={{ fontFamily: "var(--fm-font-mono)" }}>{run.environment_id}</td>
                  <td>
                    <span
                      className={`tl-pill ${
                        run.status === "completed"
                          ? "tl-pill--ok"
                          : run.status === "queued"
                            ? "tl-pill--warn"
                            : run.status === "cancelled"
                              ? "tl-pill--danger"
                              : ""
                      }`}
                    >
                      {run.status}
                    </span>
                  </td>
                  <td>{run.verdict ?? "—"}</td>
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
                    ) : (
                      "—"
                    )}
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
      )}
    </div>
  );
}

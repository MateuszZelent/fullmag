import {
  ChevronDown,
  ChevronUp,
  Cpu,
  ListChecks,
  ScrollText,
} from "lucide-react";

import type {
  AttemptEventRecord,
  LabRunRecord,
  WorkerRegistrationRecord,
} from "@testlab/contracts";

import { queueStatus } from "../model/runQueue";

export type BottomDockTabId = "events" | "queue" | "workers";

export interface BottomDockProps {
  readonly expanded: boolean;
  readonly pendingCount?: number;
  readonly error?: string;
  readonly activeTab: BottomDockTabId;
  readonly events: readonly AttemptEventRecord[];
  readonly runs: readonly LabRunRecord[];
  readonly workers: readonly WorkerRegistrationRecord[];
  readonly onSelectTab: (tab: BottomDockTabId) => void;
  readonly onToggleExpanded: () => void;
  readonly onSelectRun: (runId: string) => void;
}

function formatTime(iso: string): string {
  try {
    return new Date(iso).toLocaleTimeString("pl-PL", {
      hour: "2-digit",
      minute: "2-digit",
      second: "2-digit",
    });
  } catch {
    return iso;
  }
}

export function BottomDock(props: BottomDockProps) {
  const { pendingCount } = props;

  return (
    <div className="fm-footer" data-testid="bottom-dock">
      <div className="fm-footer__bar">
        <div className="fm-footer__tabs" role="group" aria-label="Zakładki dolnego doku FullMagValid">
          <button
            type="button"
            aria-expanded={props.expanded && props.activeTab === "events"}
            className="fm-button fm-button--ghost fm-footer__tab"
            aria-pressed={props.activeTab === "events" && props.expanded}
            onClick={() => {
              props.onSelectTab("events");
              if (!props.expanded) props.onToggleExpanded();
            }}
          >
            <ScrollText size={13} aria-hidden="true" />
            <span className="fm-footer__tab-label">Dziennik zdarzeń</span>
            <span className="fm-footer__tab-badge">{props.events.length}</span>
          </button>

          <button
            type="button"
            aria-expanded={props.expanded && props.activeTab === "queue"}
            className="fm-button fm-button--ghost fm-footer__tab"
            aria-pressed={props.activeTab === "queue" && props.expanded}
            onClick={() => {
              props.onSelectTab("queue");
              if (!props.expanded) props.onToggleExpanded();
            }}
          >
            <ListChecks size={13} aria-hidden="true" />
            <span className="fm-footer__tab-label">Kolejka</span>
            <span
              className="fm-footer__tab-badge"
              data-tone={(pendingCount ?? 0) > 0 ? "accent" : undefined}
            >
              {pendingCount ?? "—"}
            </span>
          </button>

          <button
            type="button"
            aria-expanded={props.expanded && props.activeTab === "workers"}
            className="fm-button fm-button--ghost fm-footer__tab"
            aria-pressed={props.activeTab === "workers" && props.expanded}
            onClick={() => {
              props.onSelectTab("workers");
              if (!props.expanded) props.onToggleExpanded();
            }}
          >
            <Cpu size={13} aria-hidden="true" />
            <span className="fm-footer__tab-label">Wykonawcy</span>
            <span className="fm-footer__tab-badge">{props.workers.length}</span>
          </button>
        </div>

        <button
          type="button"
          className="fm-button fm-button--ghost"
          style={{ minHeight: 26, paddingInline: 8, fontSize: 11 }}
          aria-label={props.expanded ? "Zwiń dolny dok" : "Rozwiń dolny dok"}
          data-testid="bottom-dock-toggle"
          onClick={props.onToggleExpanded}
        >
          {props.expanded ? (
            <>
              <ChevronDown size={14} aria-hidden="true" />
              <span>Zwiń</span>
            </>
          ) : (
            <>
              <ChevronUp size={14} aria-hidden="true" />
              <span>Rozwiń</span>
            </>
          )}
        </button>
      </div>

      {props.expanded ? (
        <div className="tl-dock-content">
          {props.activeTab === "events" ? (
            props.events.length === 0 ? (
              <p style={{ margin: 0, fontSize: 12, color: "var(--fm-text-muted)" }}>
                Brak zarejestrowanych zdarzeń prób. Dodaj scenariusz do kolejki, aby zobaczyć ślad zdarzeń.
              </p>
            ) : (
              <div>
                {props.events.map((evt) => (
                  <div key={evt.event_id} className="tl-log-row">
                    <span style={{ color: "var(--fm-text-muted)" }}>{formatTime(evt.created_at)}</span>
                    <span style={{ color: "var(--fm-accent-text)" }}>{evt.event_type}</span>
                    <span style={{ color: "var(--fm-text-secondary)" }}>
                      {evt.attempt_id ?? evt.lab_run_id}
                    </span>
                    <span>{evt.message}</span>
                  </div>
                ))}
              </div>
            )
          ) : props.activeTab === "queue" ? (
            props.error ? <p role="alert">Nie udało się odświeżyć kolejki. {props.error}</p> :
            props.runs.length === 0 ? (
              <p style={{ margin: 0, fontSize: 12, color: "var(--fm-text-muted)" }}>
                Kolejka jest pusta.
              </p>
            ) : (
              <table className="tl-table">
                <caption>Ostatnie uruchomienia · {props.runs.length}</caption>
                <thead>
                  <tr>
                    <th>ID uruchomienia</th>
                    <th>Scenariusz / wersja</th>
                    <th>Tryb</th>
                    <th>Środowisko</th>
                    <th>Stan</th>
                    <th>Powód oczekiwania</th>
                  </tr>
                </thead>
                <tbody>
                  {props.runs.map((run) => {
                    const attempt = run.attempts[run.attempts.length - 1];
                    return (
                      <tr key={run.lab_run_id}>
                        <td>
                          <button type="button" className="tl-run-link" onClick={() => props.onSelectRun(run.lab_run_id)}>
                            {run.lab_run_id}
                          </button>
                        </td>
                        <td style={{ fontFamily: "var(--fm-font-mono)" }}>{run.version_id}</td>
                        <td>{run.mode === "solver_headless" ? "Bez UI" : "Interfejs"}</td>
                        <td style={{ fontFamily: "var(--fm-font-mono)" }}>{run.environment_id}</td>
                        <td>{queueStatus(run).label}</td>
                        <td>{attempt?.wait_reason ?? "—"}</td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            )
          ) : (
            <div style={{ display: "grid", gap: 8 }}>
              {props.workers.length === 0 ? (
                <p style={{ margin: 0, fontSize: 12, color: "var(--fm-text-muted)" }}>
                  Brak połączonych wykonawców. Sprawdź dostępność środowisk.
                </p>
              ) : (
                <table className="tl-table">
                  <thead>
                    <tr>
                      <th>Worker ID</th>
                      <th>Typ</th>
                      <th>Tryby</th>
                      <th>Status</th>
                      <th>Ostatni heartbeat</th>
                    </tr>
                  </thead>
                  <tbody>
                    {props.workers.map((w) => (
                      <tr key={w.worker_id}>
                        <td style={{ fontFamily: "var(--fm-font-mono)" }}>{w.worker_id}</td>
                        <td style={{ fontFamily: "var(--fm-font-mono)" }}>{w.worker_type}</td>
                        <td>{w.supported_modes.join(", ")}</td>
                        <td>{w.status}</td>
                        <td>{formatTime(w.last_heartbeat_at)}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              )}
            </div>
          )}
        </div>
      ) : null}
    </div>
  );
}

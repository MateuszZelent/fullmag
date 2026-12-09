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

export type BottomDockTabId = "events" | "queue" | "workers";

export interface BottomDockProps {
  readonly expanded: boolean;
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
  const pendingCount = props.runs.filter((r) => r.status === "queued").length;

  return (
    <div className="fm-footer" data-testid="bottom-dock">
      <div className="fm-footer__bar">
        <div className="fm-footer__tabs" role="tablist" aria-label="Zakładki dolnego doku FullMagValid">
          <button
            type="button"
            role="tab"
            className="fm-button fm-button--ghost fm-footer__tab"
            aria-selected={props.activeTab === "events"}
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
            role="tab"
            className="fm-button fm-button--ghost fm-footer__tab"
            aria-selected={props.activeTab === "queue"}
            onClick={() => {
              props.onSelectTab("queue");
              if (!props.expanded) props.onToggleExpanded();
            }}
          >
            <ListChecks size={13} aria-hidden="true" />
            <span className="fm-footer__tab-label">Kolejka prób</span>
            <span
              className="fm-footer__tab-badge"
              data-tone={pendingCount > 0 ? "accent" : undefined}
            >
              {pendingCount}
            </span>
          </button>

          <button
            type="button"
            role="tab"
            className="fm-button fm-button--ghost fm-footer__tab"
            aria-selected={props.activeTab === "workers"}
            onClick={() => {
              props.onSelectTab("workers");
              if (!props.expanded) props.onToggleExpanded();
            }}
          >
            <Cpu size={13} aria-hidden="true" />
            <span className="fm-footer__tab-label">Wykonawcy i protokół</span>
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
            props.runs.length === 0 ? (
              <p style={{ margin: 0, fontSize: 12, color: "var(--fm-text-muted)" }}>
                Kolejka jest pusta.
              </p>
            ) : (
              <table className="tl-table">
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
                      <tr
                        key={run.lab_run_id}
                        style={{ cursor: "pointer" }}
                        onClick={() => props.onSelectRun(run.lab_run_id)}
                      >
                        <td style={{ fontFamily: "var(--fm-font-mono)" }}>{run.lab_run_id}</td>
                        <td style={{ fontFamily: "var(--fm-font-mono)" }}>{run.version_id}</td>
                        <td>{run.mode === "solver_headless" ? "Solvery bez UI" : `UI (${run.ui_scope})`}</td>
                        <td style={{ fontFamily: "var(--fm-font-mono)" }}>{run.environment_id}</td>
                        <td>{run.status}</td>
                        <td>{attempt?.wait_reason ?? "—"}</td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            )
          ) : (
            <div style={{ display: "grid", gap: 8 }}>
              <p style={{ margin: 0, fontSize: 12, color: "var(--fm-text-secondary)" }}>
                Wspólny protokół przydziału pracy: <code>POST /api/workers/register</code> ·{" "}
                <code>POST /api/workers/claim</code> ·{" "}
                <code>POST /api/workers/attempts/:id/heartbeat</code> ·{" "}
                <code>POST /api/workers/attempts/:id/events</code> ·{" "}
                <code>POST /api/workers/attempts/:id/complete</code>
              </p>
              {props.workers.length === 0 ? (
                <p style={{ margin: 0, fontSize: 12, color: "var(--fm-text-muted)" }}>
                  Brak podłączonych workerów w Etapie 1 (usługi runner-solver i runner-ui uruchamiane są od Etapu 2).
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

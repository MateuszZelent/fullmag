import {
  ChevronDown,
  ChevronUp,
  Cpu,
  ListChecks,
  ScrollText,
} from "lucide-react";

import { useEffect, useRef, useState } from "react";
import type {
  AttemptEventRecord,
  PortalStreamMessage,
  LabRunRecord,
  WorkerRegistrationRecord,
} from "@testlab/contracts";

import { testlabApi } from "../api/client";
import { useToolbarRovingFocus } from "../hooks/useToolbarRovingFocus";
import { mergePortalEvents } from "../model/portalEvents";
import { queueStatus } from "../model/runQueue";

export type BottomDockTabId = "events" | "queue" | "workers";

export interface BottomDockProps {
  readonly expanded: boolean;
  readonly status: React.ReactNode;
  readonly pendingCount?: number;
  readonly error?: string;
  readonly activeTab: BottomDockTabId;
  readonly stream: EventSource | null;
  readonly refreshRevision: number;
  readonly workersReady: boolean;
  readonly runs: readonly LabRunRecord[];
  readonly runsPending: boolean;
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

function EventLog({ stream, refreshRevision, onSelectRun }: Pick<BottomDockProps, "stream" | "refreshRevision" | "onSelectRun">) {
  const [events, setEvents] = useState<AttemptEventRecord[]>([]);
  const [state, setState] = useState<"loading" | "ready" | "error">("loading");
  const [retry, setRetry] = useState(0);

  useEffect(() => {
    if (!stream) return;
    const onEvent = (ev: MessageEvent) => {
      try {
        const msg = JSON.parse(ev.data) as PortalStreamMessage;
        const event = (msg.payload as { event?: AttemptEventRecord }).event;
        if (event?.event_id) setEvents(previous => mergePortalEvents(previous, [event]));
      } catch {
        // Ignore malformed live messages. Reconnect also refreshes the snapshot.
      }
    };
    stream.addEventListener("event.created", onEvent as EventListener);
    return () => stream.removeEventListener("event.created", onEvent as EventListener);
  }, [stream]);

  useEffect(() => {
    let active = true;
    setState("loading");
    void testlabApi.listEvents(80).then(snapshot => {
      if (!active) return;
      setEvents(previous => mergePortalEvents(previous, snapshot));
      setState("ready");
    }).catch(() => { if (active) setState("error"); });
    return () => { active = false; };
  }, [refreshRevision, retry]);

  return (
    <div className="tl-event-log">
      {state === "loading" && <span role="status">Pobieranie zdarzeń…</span>}
      {state === "error" && (
        <div className="tl-events-error" role="alert">
          Nie udało się odświeżyć dziennika.
          <button type="button" className="fm-button fm-button--secondary" onClick={() => setRetry(n => n + 1)}>
            Spróbuj ponownie
          </button>
        </div>
      )}
      {state === "ready" && !events.length && <span>Brak zarejestrowanych zdarzeń.</span>}
      {events.map(evt => (
        <div key={evt.event_id} className="tl-log-row" data-level={evt.level}>
          <time dateTime={evt.created_at}>{formatTime(evt.created_at)}</time>
          <span>{evt.event_type}</span>
          <button type="button" className="tl-run-link" onClick={() => onSelectRun(evt.lab_run_id)}
            aria-label={"Otwórz uruchomienie " + evt.lab_run_id}>{evt.attempt_id ?? evt.lab_run_id}</button>
          <span>{evt.message}</span>
        </div>
      ))}
    </div>
  );
}

export function BottomDock(props: BottomDockProps) {
  const toolbarRef = useRef<HTMLDivElement>(null);
  const tabs = [
    { id: "events", label: "Dziennik zdarzeń", icon: ScrollText, count: null },
    { id: "queue", label: "Kolejka", icon: ListChecks, count: props.pendingCount },
    { id: "workers", label: "Wykonawcy", icon: Cpu, count: props.workersReady ? props.workers.length : null },
  ] as const;
  const onTabsKeyDown = useToolbarRovingFocus(toolbarRef, {
    orientation: "horizontal",
    deps: [props.activeTab, props.expanded],
  });

  return (
    <div className="fm-footer" data-testid="bottom-dock">
      <div className="fm-footer__bar">
        <div
          ref={toolbarRef}
          className="fm-footer__tabs"
          role="toolbar"
          aria-label="Aktywność Hubu"
          onKeyDown={onTabsKeyDown}
        >
          {tabs.map(({ id, label, icon: Icon, count }) => {
            const current = props.activeTab === id && props.expanded;
            return (
              <button type="button" key={id} className="fm-footer__tab"
                aria-label={label + (count == null ? "" : " (" + count + ")")} title={label}
                aria-expanded={current} onClick={() => {
                  props.onSelectTab(id);
                  if (!props.expanded || current) props.onToggleExpanded();
                }}>
                <Icon size={16} aria-hidden="true" />
                <span className="fm-footer__tab-label">{label}</span>
                {count != null && <span className="fm-footer__tab-badge">{count}</span>}
              </button>
            );
          })}
        </div>
        {props.status}
        <button type="button" className="tl-icon-btn" data-testid="bottom-dock-toggle"
          aria-label={props.expanded ? "Zwiń dolny panel" : "Rozwiń dolny panel"}
          aria-expanded={props.expanded} onClick={props.onToggleExpanded}>
          {props.expanded ? <ChevronDown size={17} aria-hidden="true" /> : <ChevronUp size={17} aria-hidden="true" />}
        </button>
      </div>

      {props.expanded ? (
        <div className="tl-dock-content" role="region" aria-label={tabs.find(tab => tab.id === props.activeTab)?.label} tabIndex={0}>
          {props.activeTab === "events" ? (
            <EventLog stream={props.stream} refreshRevision={props.refreshRevision} onSelectRun={props.onSelectRun} />
          ) : props.activeTab === "queue" ? (
            props.error ? <p role="alert">Nie udało się odświeżyć kolejki. {props.error}</p> :
            props.runsPending && props.runs.length === 0 ? <p role="status">Pobieranie kolejki…</p> :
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
              {!props.workersReady ? <p role="status">Brak danych o wykonawcach.</p> : props.workers.length === 0 ? (
                <p style={{ margin: 0, fontSize: 12, color: "var(--fm-text-muted)" }}>
                  Brak połączonych wykonawców. Sprawdź dostępność środowisk.
                </p>
              ) : (
                <table className="tl-table">
                  <thead>
                    <tr>
                      <th>Identyfikator wykonawcy</th>
                      <th>Typ</th>
                      <th>Tryby</th>
                      <th>Status</th>
                      <th>Ostatni kontakt</th>
                    </tr>
                  </thead>
                  <tbody>
                    {props.workers.map((w) => (
                      <tr key={w.worker_id}>
                        <td style={{ fontFamily: "var(--fm-font-mono)" }}>{w.worker_id}</td>
                        <td style={{ fontFamily: "var(--fm-font-mono)" }}>{w.worker_type}</td>
                        <td>{w.supported_modes.map(mode => mode === "ui" ? "Interfejs" : "Solver").join(", ")}</td>
                        <td>{w.status === "online" ? "Online" : w.status === "busy" ? "Zajęty" : "Offline"}</td>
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

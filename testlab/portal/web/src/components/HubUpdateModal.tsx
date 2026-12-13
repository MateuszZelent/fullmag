import {
  AlertTriangle,
  ArrowUpCircle,
  CheckCircle2,
  GitCommitHorizontal,
  Loader2,
  RefreshCw,
  RotateCcw,
  ShieldCheck,
  X,
} from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";

import type { HubUpdaterState, HubUpdateStatusSnapshot } from "@testlab/contracts";
import { ApiClientError, testlabApi } from "../api/client";
import { shortSha } from "../model/v2Helpers";
import { PortalDialog } from "./PortalDialog";
import { ConfirmDialog } from "./ConfirmDialog";

export interface HubUpdateModalProps {
  readonly hasPendingEdits: boolean;
  readonly isAdmin: boolean;
  readonly onClose: () => void;
  readonly onStatusChange?: (status: HubUpdateStatusSnapshot) => void;
}

const PROGRESS_STAGES: ReadonlyArray<{ readonly id: HubUpdaterState; readonly label: string }> = [
  { id: "checking", label: "Sprawdzanie" },
  { id: "downloading", label: "Pobieranie" },
  { id: "building", label: "Budowanie (app-next)" },
  { id: "backing_up", label: "Kopia SQLite" },
  { id: "swapping", label: "Podmiana" },
  { id: "verifying", label: "Weryfikacja" },
];

function stateLabel(state: HubUpdaterState): string {
  switch (state) {
    case "queued":
      return "W kolejce uruchomienia…";
    case "checking":
      return "Sprawdzanie origin/master…";
    case "downloading":
      return "Pobieranie archiwum commita…";
    case "building":
      return "Budowanie w tle (Hub działa)…";
    case "backing_up":
      return "Kopia zapasowa SQLite…";
    case "swapping":
      return "Atomowa podmiana i restart…";
    case "verifying":
      return "Weryfikacja /api/health…";
    case "succeeded":
      return "Zaktualizowano pomyślnie";
    case "up_to_date":
      return "Aktualny";
    case "rolled_back":
      return "Przywrócono poprzednią wersję";
    case "failed":
      return "Błąd aktualizacji";
    default:
      return "Bezczynny";
  }
}

function formatIsoShort(iso: string | null): string {
  if (!iso) return "—";
  try {
    return new Date(iso).toLocaleString("pl-PL", {
      year: "numeric",
      month: "2-digit",
      day: "2-digit",
      hour: "2-digit",
      minute: "2-digit",
      second: "2-digit",
    });
  } catch {
    return iso;
  }
}

function versionSummary(status: HubUpdateStatusSnapshot | null) {
  if (!status) return { label: "Łączenie…", tone: "muted" };
  if (status.in_progress) return { label: stateLabel(status.updater_state), tone: "warn" };
  if (status.updater_state === "rolled_back" || status.updater_state === "failed") {
    return { label: stateLabel(status.updater_state), tone: "danger" };
  }
  if (!status.supported) return { label: "Aktualizacja niedostępna", tone: "warn" };
  if (status.diff_status === "unknown" && status.update_available) {
    return { label: "Oczekiwanie na porównanie Git", tone: "warn" };
  }
  if (status.update_available) return { label: "Dostępna aktualizacja", tone: "solver" };
  if (!status.installed_commit_sha || !status.remote_commit_sha || !status.diff_status || status.diff_status === "unknown") {
    return { label: "Brak porównania wersji", tone: "muted" };
  }
  if (status.diff_status !== "identical") {
    return { label: "Lokalna wersja różni się od zdalnej", tone: "warn" };
  }
  return { label: "Hub aktualny", tone: "ok" };
}

export function HubUpdateModal(props: HubUpdateModalProps) {
  const [snapshot, setSnapshot] = useState<HubUpdateStatusSnapshot | null>(null);
  const [loading, setLoading] = useState(false);
  const [triggering, setTriggering] = useState(false);
  const [savingSettings, setSavingSettings] = useState(false);
  const [restarting, setRestarting] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const [confirmUpdate, setConfirmUpdate] = useState(false);
  const [reloadReady, setReloadReady] = useState(false);
  const requested = useRef(0);
  const progress = useRef(false);
  const installed = useRef<string | null>(null);
  const { onStatusChange } = props;

  const apply = useCallback((data: HubUpdateStatusSnapshot) => {
    const changed = installed.current && data.installed_commit_sha &&
      installed.current !== data.installed_commit_sha;
    if (changed || (progress.current && !data.in_progress && data.updater_state === "succeeded")) {
      setReloadReady(true);
    }
    installed.current = data.installed_commit_sha;
    progress.current = data.in_progress;
    setRestarting(false);
    setSnapshot(data);
    onStatusChange?.(data);
  }, [onStatusChange]);

  const loadStatus = useCallback(async (silent = false) => {
    const request = ++requested.current;
    if (!silent) setLoading(true);
    try {
      const data = await testlabApi.getHubUpdateStatus();
      if (request !== requested.current) return;
      apply(data);
      setError(null);
    } catch (reason) {
      if (request !== requested.current) return;
      if (progress.current && !(reason instanceof ApiClientError && reason.status < 500)) {
        setRestarting(true);
      } else {
        setError(reason instanceof ApiClientError ? reason.message : "Nie udało się odczytać stanu aktualizacji Hubu.");
      }
    } finally {
      if (request === requested.current) setLoading(false);
    }
  }, [apply]);

  useEffect(() => {
    void loadStatus();
    return () => { requested.current++; };
  }, [loadStatus]);

  // Wait for each response before polling again, also during a restart.
  useEffect(() => {
    if (!snapshot?.in_progress || loading || triggering || savingSettings) return;
    let active = true;
    const poll = async () => {
      await loadStatus(true);
      if (active) timer = window.setTimeout(poll, 2000);
    };
    let timer = window.setTimeout(poll, 2000);
    return () => {
      active = false;
      window.clearTimeout(timer);
    };
  }, [snapshot?.in_progress, loading, triggering, savingSettings, loadStatus]);

  const handleTriggerUpdate = async () => {
    setConfirmUpdate(false);
    if (props.hasPendingEdits || triggering || snapshot?.in_progress) return;
    requested.current++;
    setTriggering(true);
    setError(null);
    try {
      const updated = await testlabApi.triggerHubUpdate();
      apply(updated);
    } catch (err) {
      setError(err instanceof ApiClientError ? err.message : "Nie udało się uruchomić aktualizacji Hubu.");
    } finally {
      setTriggering(false);
    }
  };

  const handleToggleSetting = async (
    key: "auto_update_enabled" | "auto_update_only_when_idle",
    value: boolean,
  ) => {
    requested.current++;
    setSavingSettings(true);
    setError(null);
    try {
      const updated = await testlabApi.updateHubUpdateSettings({ [key]: value });
      apply(updated);
    } catch (err) {
      setError(err instanceof ApiClientError ? err.message : "Nie udało się zapisać ustawień aktualizacji.");
    } finally {
      setSavingSettings(false);
    }
  };

  const summary = versionSummary(snapshot);
  const activeStageIndex = snapshot
    ? PROGRESS_STAGES.findIndex((st) => st.id === snapshot.updater_state)
    : -1;

  return (
    <PortalDialog className="tl-management" label="Aktualizacja Hubu" testId="hub-update-modal" onDismiss={props.onClose}>
      <div className="tl-tokens-dialog">
        <div className="tl-tokens-dialog__head">
          <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
            <ArrowUpCircle size={16} aria-hidden="true" />
            <div>
              <h2 className="tl-surface-card__title" style={{ margin: 0 }}>
                Aktualizacja Hubu FullMagValid
              </h2>
              <p className="tl-surface-card__subtitle" style={{ margin: 0 }}>
                Sprawdź wersję usługi, ustawienia automatyczne i wynik ostatniej aktualizacji.
              </p>
            </div>
          </div>

          <button
            type="button"
            className="tl-icon-btn"
            aria-label="Zamknij okno aktualizacji Hubu"
            onClick={props.onClose}
          >
            <X size={16} aria-hidden="true" />
          </button>
        </div>

        <div className="tl-tokens-dialog__body">
          {!props.isAdmin ? (
            <div className="tl-alert tl-alert--warn" role="alert">
              Ustawienia i aktualizacja Hubu są dostępne wyłącznie dla administratora.
            </div>
          ) : null}

          {error ? (
            <div className="tl-alert tl-alert--danger" role="alert">
              <span>{error}</span>{" "}
              <button type="button" className="fm-button fm-button--secondary" disabled={loading} onClick={() => void loadStatus()}>Ponów odczyt</button>
            </div>
          ) : null}

          {restarting ? (
            <div className="tl-alert tl-alert--info" role="status">
              <Loader2 size={14} className="tl-spin" style={{ verticalAlign: "-2px", marginRight: 6 }} aria-hidden="true" />
              Czekamy na połączenie z Hubem. Podczas restartu może to chwilę potrwać.
            </div>
          ) : null}

          {reloadReady && (
            <div className="tl-alert tl-alert--ok" role="status">
              {props.hasPendingEdits ? "Hub zmienił wersję. Zapisz zmiany przed odświeżeniem strony." : "Hub zmienił wersję. "}
              <button type="button" className="fm-button fm-button--secondary" disabled={props.hasPendingEdits}
                onClick={() => window.location.reload()}>Odśwież stronę</button>
            </div>
          )}
          {loading && !snapshot ? (
            <p style={{ fontSize: 12, color: "var(--fm-text-muted)", margin: 0 }}>
              Odczytywanie stanu aktualizacji Hubu…
            </p>
          ) : snapshot ? (
            <>
              {/* Version comparison card */}
              <div className="tl-surface-card" style={{ padding: 12 }}>
                <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
                  <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
                    <span role="status" className={`tl-pill tl-pill--${summary.tone}`}>
                      {summary.label}
                    </span>
                    <span style={{ fontSize: 12, color: "var(--fm-text-secondary)" }}>
                      {snapshot.update_reason}
                    </span>
                  </div>

                  <button
                    type="button"
                    className="fm-button fm-button--secondary"
                    style={{ minHeight: 26, paddingInline: 8, fontSize: 11 }}
                    disabled={loading || triggering || savingSettings}
                    onClick={() => void loadStatus()}
                  >
                    <RefreshCw size={11} className={loading ? "tl-spin" : undefined} aria-hidden="true" />
                    <span>Odśwież</span>
                  </button>
                </div>

                <div
                  style={{
                    display: "grid",
                    gridTemplateColumns: "repeat(auto-fit, minmax(min(100%, 220px), 1fr))",
                    gap: 10,
                    marginTop: 10,
                    fontSize: 12,
                  }}
                >
                  <div style={{ padding: 8, borderRadius: 6, background: "var(--fm-surface-subtle, rgba(127,127,127,0.08))" }}>
                    <div className="tl-section-kicker" style={{ marginBottom: 4 }}>Zainstalowany Hub</div>
                    <div style={{ fontFamily: "var(--fm-font-mono)", fontWeight: 600 }}>
                      <GitCommitHorizontal size={13} style={{ verticalAlign: "-2px", marginRight: 4 }} aria-hidden="true" />
                      {snapshot.installed_commit_sha ? shortSha(snapshot.installed_commit_sha) : "brak stempla"}
                      {snapshot.installed_branch ? ` (${snapshot.installed_branch})` : ""}
                    </div>
                    <div style={{ fontSize: 11, color: "var(--fm-text-muted)", marginTop: 2 }}>
                      Build: {formatIsoShort(snapshot.installed_built_at)}
                    </div>
                  </div>

                  <div style={{ padding: 8, borderRadius: 6, background: "var(--fm-surface-subtle, rgba(127,127,127,0.08))" }}>
                    <div className="tl-section-kicker" style={{ marginBottom: 4 }}>
                      Docelowy origin/{snapshot.target_branch}
                    </div>
                    <div style={{ fontFamily: "var(--fm-font-mono)", fontWeight: 600 }}>
                      <GitCommitHorizontal size={13} style={{ verticalAlign: "-2px", marginRight: 4 }} aria-hidden="true" />
                      {snapshot.remote_commit_sha ? shortSha(snapshot.remote_commit_sha) : "niezsynchronizowany"}
                      {typeof snapshot.commits_behind === "number" && snapshot.commits_behind > 0
                        ? ` (+${snapshot.commits_behind})`
                        : ""}
                    </div>
                    <div
                      style={{
                        fontSize: 11,
                        color: "var(--fm-text-muted)",
                        marginTop: 2,
                        whiteSpace: "nowrap",
                        overflow: "hidden",
                        textOverflow: "ellipsis",
                      }}
                      title={snapshot.remote_commit_title ?? undefined}
                    >
                      {snapshot.remote_commit_title ?? formatIsoShort(snapshot.remote_commit_date)}
                    </div>
                  </div>
                </div>

                {snapshot.testlab_files_changed.length > 0 ? (
                  <details className="tl-update-files">
                    <summary>
                      {snapshot.diff_status === "unknown" ? "Niepełna lista zmienionych plików Hubu" : "Zmienione pliki Hubu"}{" "}
                      ({snapshot.testlab_files_changed_total})
                    </summary>
                    <ul>
                      {snapshot.testlab_files_changed.map(f => <li key={f}><code>{f}</code></li>)}
                    </ul>
                    {snapshot.testlab_files_changed_total > snapshot.testlab_files_changed.length && (
                      <p>Hub zwrócił {snapshot.testlab_files_changed.length} z {snapshot.testlab_files_changed_total} ścieżek.</p>
                    )}
                  </details>
                ) : null}

                {/* Progress pipeline when active */}
                {snapshot.in_progress ? (
                  <div style={{ marginTop: 12, display: "flex", flexWrap: "wrap", gap: 6, alignItems: "center" }}>
                    {PROGRESS_STAGES.map((st, idx) => {
                      const isCurrent = st.id === snapshot.updater_state;
                      const isDone = activeStageIndex > idx;
                      return (
                        <span
                          key={st.id}
                          className={`tl-pill ${isDone ? "tl-pill--ok" : isCurrent ? "tl-pill--warn" : ""}`}
                          style={{ fontSize: 11 }}
                        >
                          {isDone ? (
                            <CheckCircle2 size={11} aria-hidden="true" />
                          ) : isCurrent ? (
                            <Loader2 size={11} className="tl-spin" aria-hidden="true" />
                          ) : null}
                          <span>{st.label}</span>
                        </span>
                      );
                    })}
                  </div>
                ) : null}

                {snapshot.last_error ? (
                  <div
                    className={`tl-alert ${snapshot.updater_state === "rolled_back" ? "tl-alert--warn" : "tl-alert--danger"}`}
                    style={{ marginTop: 10, whiteSpace: "pre-wrap", fontSize: 11 }}
                    role="alert"
                  >
                    {snapshot.updater_state === "rolled_back" ? (
                      <RotateCcw size={13} style={{ verticalAlign: "-2px", marginRight: 6 }} aria-hidden="true" />
                    ) : (
                      <AlertTriangle size={13} style={{ verticalAlign: "-2px", marginRight: 6 }} aria-hidden="true" />
                    )}
                    {snapshot.last_error}
                  </div>
                ) : null}

                {!snapshot.supported && snapshot.unsupported_reason ? (
                  <div className="tl-alert tl-alert--warn" style={{ marginTop: 10, fontSize: 12 }}>
                    {snapshot.unsupported_reason}
                  </div>
                ) : null}

                {props.hasPendingEdits && (
                  <p className="tl-alert tl-alert--info">Zapisz lub odrzuć zmiany w edytorze przed aktualizacją.</p>
                )}
                {snapshot.queue_busy && snapshot.supported ? (
                  <div className="tl-alert tl-alert--warn" style={{ marginTop: 10, fontSize: 12 }}>
                    W toku {snapshot.queue_running}, w kolejce {snapshot.queue_pending}. Restart Hubu na krótko przerwie połączenie.
                  </div>
                ) : null}

                <div style={{ marginTop: 12, display: "flex", justifyContent: "space-between", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
                  <span style={{ fontSize: 11, color: "var(--fm-text-muted)" }}>
                    <ShieldCheck size={12} style={{ verticalAlign: "-2px", marginRight: 4 }} aria-hidden="true" />
                    Zadanie: <code>{snapshot.updater_task_name ?? "niezarejestrowane"}</code> · źródło: wyłącznie <code>origin/{snapshot.target_branch}</code>
                  </span>

                  <button
                    type="button"
                    className="fm-button fm-button--primary"
                    data-testid="hub-update-trigger-btn"
                    disabled={!props.isAdmin || !snapshot.supported || snapshot.in_progress || triggering || savingSettings || loading || props.hasPendingEdits}
                    onClick={() => setConfirmUpdate(true)}
                  >
                    {snapshot.in_progress || triggering ? (
                      <Loader2 size={14} className="tl-spin" aria-hidden="true" />
                    ) : (
                      <ArrowUpCircle size={14} aria-hidden="true" />
                    )}
                    <span>
                      {snapshot.in_progress
                        ? stateLabel(snapshot.updater_state)
                        : snapshot.update_available
                          ? `Aktualizuj Hub do origin/${snapshot.target_branch}`
                          : `Wymuś przeinstalowanie z origin/${snapshot.target_branch}`}
                    </span>
                  </button>
                </div>
              </div>

              {/* Automatic update toggles */}
              <div className="tl-surface-card" style={{ padding: 12 }}>
                <h3 className="tl-section-kicker" style={{ marginTop: 0, marginBottom: 8 }}>
                  Automatyczna aktualizacja Hubu
                </h3>

                <label
                  style={{
                    display: "flex",
                    alignItems: "flex-start",
                    gap: 8,
                    fontSize: 12,
                    cursor: props.isAdmin && !savingSettings ? "pointer" : "default",
                    marginBottom: 8,
                  }}
                >
                  <input
                    type="checkbox"
                    data-testid="hub-auto-update-toggle"
                    checked={snapshot.auto_update_enabled}
                    disabled={!props.isAdmin || savingSettings || triggering || loading}
                    onChange={(e) => void handleToggleSetting("auto_update_enabled", e.target.checked)}
                    style={{ marginTop: 2 }}
                  />
                  <span>
                    <strong>Aktualizuj automatycznie po zmianach w <code>testlab/**</code> na <code>origin/{snapshot.target_branch}</code></strong>
                    <div style={{ fontSize: 11, color: "var(--fm-text-muted)" }}>
                      Po synchronizacji Hub sprawdza zmiany w katalogu <code>testlab</code>. Pomija wersję, której aktualizacja wcześniej się nie powiodła.
                    </div>
                  </span>
                </label>

                <label
                  style={{
                    display: "flex",
                    alignItems: "flex-start",
                    gap: 8,
                    fontSize: 12,
                    cursor: props.isAdmin && !savingSettings ? "pointer" : "default",
                    }}
                >
                  <input
                    type="checkbox"
                    data-testid="hub-auto-update-idle-toggle"
                    checked={snapshot.auto_update_only_when_idle}
                    disabled={!props.isAdmin || savingSettings || triggering || loading}
                    onChange={(e) => void handleToggleSetting("auto_update_only_when_idle", e.target.checked)}
                    style={{ marginTop: 2 }}
                  />
                  <span>
                    <strong>Czekaj na pustą kolejkę zadań</strong>
                    <div style={{ fontSize: 11, color: "var(--fm-text-muted)" }}>
                      Zalecane — automatyczna aktualizacja poczeka, aż zakończą się wszystkie uruchomienia w kolejce.
                    </div>
                  </span>
                </label>
              </div>

              {/* Last run & log tail */}
              <div className="tl-surface-card" style={{ padding: 12 }}>
                <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", marginBottom: 6 }}>
                  <h3 className="tl-section-kicker" style={{ margin: 0 }}>
                    Log aktualizatora (updater.log)
                  </h3>
                  <span style={{ fontSize: 11, color: "var(--fm-text-muted)" }}>
                    Ostatni stan: <strong>{stateLabel(snapshot.updater_state)}</strong>
                    {snapshot.last_finished_at ? ` · ${formatIsoShort(snapshot.last_finished_at)}` : ""}
                  </span>
                </div>
                {snapshot.last_backup_path ? (
                  <div style={{ fontSize: 11, color: "var(--fm-text-muted)", marginBottom: 6 }}>
                    Ostatnia kopia SQLite: <code>{snapshot.last_backup_path}</code>
                  </div>
                ) : null}
                <pre
                  style={{
                    margin: 0,
                    maxHeight: 180,
                    overflow: "auto",
                    padding: 8,
                    borderRadius: 6,
                    fontSize: 11,
                    lineHeight: 1.45,
                    fontFamily: "var(--fm-font-mono)",
                    background: "var(--fm-surface-subtle, rgba(0,0,0,0.22))",
                    whiteSpace: "pre-wrap",
                    wordBreak: "break-word",
                  }}
                >
                  {snapshot.log_tail.trim() || "Brak wpisów w updater.log — pierwsza aktualizacja z UI zapisze tutaj szczegółowy przebieg."}
                </pre>
              </div>
            </>
          ) : null}
        </div>
      </div>
      {confirmUpdate && snapshot && (
        <ConfirmDialog open destructive title={snapshot.update_available ? "Zaktualizować Hub?" : "Zainstalować Hub ponownie?"}
          message={`Źródło to origin/${snapshot.target_branch}. Operacja wymaga krótkiego restartu Hubu.` +
            (snapshot.queue_busy ? " W kolejce są aktywne zadania." : "")}
          confirmLabel={snapshot.update_available ? "Aktualizuj i uruchom ponownie" : "Zainstaluj ponownie"}
          onCancel={() => setConfirmUpdate(false)} onConfirm={() => void handleTriggerUpdate()} />
      )}
    </PortalDialog>
  );
}

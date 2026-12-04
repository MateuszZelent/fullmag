import { Download, RefreshCw, Square } from "lucide-react";
import { useState } from "react";

import type { LabRunRecord, ScenarioMode, Verdict } from "@testlab/contracts";
import { testlabApi } from "../api/client";

export interface QueueViewProps {
  readonly runs: readonly LabRunRecord[];
  readonly selectedRunId: string | null;
  readonly onSelectRun: (runId: string) => void;
  readonly onCancelRun: (runId: string) => void;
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

function formatBytes(bytes: number | null | undefined): string {
  if (bytes === null || bytes === undefined) return "—";
  if (bytes >= 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MiB`;
  if (bytes >= 1024) return `${(bytes / 1024).toFixed(1)} KiB`;
  return `${bytes} B`;
}

function formatCompactJson(value: unknown): string {
  if (value === null || value === undefined) return "—";
  if (typeof value === "string" || typeof value === "number" || typeof value === "boolean") {
    return String(value);
  }
  return JSON.stringify(value);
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
  const selectedAttempt = selectedRun?.attempts[selectedRun.attempts.length - 1] ?? null;

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 14 }}>
      <div className="tl-surface-card" data-testid="queue-view">
        <div className="tl-surface-card__header">
          <div>
            <h2 className="tl-surface-card__title">Trwała kolejka i historia uruchomień</h2>
            <p className="tl-surface-card__subtitle">
              Wszystkie zlecenia RUN, przypięte wersje scenariuszy, rezerwacje zasobów, dowody asercji i telemetria przetrwają restart kontenera <code>portal</code>.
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
                    <td>
                      <span className={`tl-pill ${verdictPillClass(run.verdict)}`}>
                        {verdictLabel(run.verdict)}
                      </span>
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

      {selectedRun && selectedAttempt ? (
        <div className="tl-surface-card" data-testid="attempt-report-card">
          <div className="tl-surface-card__header">
            <div>
              <h3 className="tl-surface-card__title">
                Raport próby <code>{selectedAttempt.attempt_id}</code> ({selectedRun.version_id})
              </h3>
              <p className="tl-surface-card__subtitle">
                Wykonanie celu: <code>{selectedAttempt.target_execution_id ?? "nieprzypisane"}</code> ·
                Profil: <code>{selectedAttempt.resolved_profile ?? selectedAttempt.requested_profile}</code> ·
                Czas solvera: <code>{selectedAttempt.solver_duration_ms !== null ? `${selectedAttempt.solver_duration_ms} ms` : "nie dotyczy"}</code>
              </p>
            </div>
            <span className={`tl-pill ${verdictPillClass(selectedAttempt.verdict)}`}>
              {verdictLabel(selectedAttempt.verdict)}
            </span>
          </div>

          {selectedAttempt.result && selectedAttempt.result.verification_reasons.length > 0 ? (
            <div className="tl-alert tl-alert--warn" style={{ marginBottom: 12 }}>
              <strong>Powody weryfikatora portalu:</strong>{" "}
              <code>{selectedAttempt.result.verification_reasons.join(", ")}</code>
            </div>
          ) : null}

          <h4 style={{ margin: "0 0 8px", fontSize: 12, textTransform: "uppercase", letterSpacing: "0.04em", color: "var(--fm-text-muted)" }}>
            Dowody asercji ({selectedAttempt.evidence.length})
          </h4>
          {selectedAttempt.evidence.length === 0 ? (
            <p style={{ margin: "0 0 12px", fontSize: 12, color: "var(--fm-text-muted)" }}>
              Brak zarejestrowanych dowodów asercji dla tej próby.
            </p>
          ) : (
            <table className="tl-table" style={{ marginBottom: 14 }}>
              <thead>
                <tr>
                  <th>assertion_id</th>
                  <th>Typ</th>
                  <th>Producent</th>
                  <th>Oczekiwane</th>
                  <th>Zaobserwowane</th>
                  <th>Odchylenie / powód</th>
                  <th>Wynik</th>
                </tr>
              </thead>
              <tbody>
                {selectedAttempt.evidence.map((ev) => (
                  <tr key={ev.evidence_id}>
                    <td style={{ fontFamily: "var(--fm-font-mono)", fontWeight: 600 }}>{ev.assertion_id}</td>
                    <td><code>{ev.kind}</code></td>
                    <td><code>{ev.producer_id}</code></td>
                    <td style={{ fontFamily: "var(--fm-font-mono)", fontSize: 11 }}>{formatCompactJson(ev.expected)}</td>
                    <td style={{ fontFamily: "var(--fm-font-mono)", fontSize: 11 }}>{formatCompactJson(ev.observed)}</td>
                    <td style={{ fontFamily: "var(--fm-font-mono)", fontSize: 11 }}>{formatCompactJson(ev.deviation)}</td>
                    <td>
                      <span className={`tl-pill ${ev.passed ? "tl-pill--ok" : "tl-pill--danger"}`}>
                        {ev.passed ? "OK" : "BŁĄD"}
                      </span>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          )}

          {selectedAttempt.telemetry ? (
            <div style={{ marginBottom: 14 }}>
              <h4 style={{ margin: "0 0 8px", fontSize: 12, textTransform: "uppercase", letterSpacing: "0.04em", color: "var(--fm-text-muted)" }}>
                Telemetria próby ({selectedAttempt.telemetry.telemetry_profile_version})
              </h4>
              <div style={{ display: "flex", flexWrap: "wrap", gap: 8, fontSize: 12 }}>
                <span className={`tl-pill ${selectedAttempt.telemetry.telemetry_complete ? "tl-pill--ok" : "tl-pill--warn"}`}>
                  Kompletność: {selectedAttempt.telemetry.telemetry_complete ? "kompletna" : "niekompletna"}
                </span>
                <span className="tl-pill">CPU: {selectedAttempt.telemetry.cpu_time_s ?? "—"} s</span>
                <span className="tl-pill">RAM szczyt: {formatBytes(selectedAttempt.telemetry.ram_peak_bytes)}</span>
                {selectedAttempt.telemetry.gpu_device_id ? (
                  <span className="tl-pill">
                    GPU: {selectedAttempt.telemetry.gpu_avg_util_pct ?? "—"}% · VRAM: {formatBytes(selectedAttempt.telemetry.vram_peak_bytes)}
                  </span>
                ) : null}
                {selectedAttempt.telemetry.missing_required_metrics.length > 0 ? (
                  <span className="tl-pill tl-pill--danger">
                    Brakujące metryki: {selectedAttempt.telemetry.missing_required_metrics.join(", ")}
                  </span>
                ) : null}
              </div>
            </div>
          ) : null}

          <h4 style={{ margin: "0 0 8px", fontSize: 12, textTransform: "uppercase", letterSpacing: "0.04em", color: "var(--fm-text-muted)" }}>
            Artefakty próby ({selectedAttempt.artifacts?.length ?? 0})
          </h4>
          {selectedAttempt.artifacts && selectedAttempt.artifacts.length > 0 ? (
            <div style={{ display: "flex", flexWrap: "wrap", gap: 8 }}>
              {selectedAttempt.artifacts.map((art) => (
                <a
                  key={art.artifact_id}
                  href={testlabApi.artifactDownloadUrl(selectedAttempt.attempt_id, art.relative_path)}
                  target="_blank"
                  rel="noreferrer"
                  className="fm-button fm-button--secondary"
                  style={{ paddingInline: 10, textDecoration: "none", fontSize: 11 }}
                >
                  <Download size={12} aria-hidden="true" />
                  <span>{art.relative_path}</span>
                  <span style={{ color: "var(--fm-text-muted)" }}>({formatBytes(art.size_bytes)})</span>
                </a>
              ))}
            </div>
          ) : (
            <p style={{ margin: 0, fontSize: 12, color: "var(--fm-text-muted)" }}>
              Brak przesłanych artefaktów dla tej próby.
            </p>
          )}
        </div>
      ) : null}
    </div>
  );
}

import { CalendarClock, Play, Plus } from "lucide-react";
import { useState } from "react";

import type {
  ScenarioRecord,
  ScheduleRecord,
  TestPipelineRecord,
  TestSuiteRecord,
} from "@testlab/contracts";
import { ConfirmDialog } from "./ConfirmDialog";
import { testlabApi } from "../api/client";
import { usePortalReadOnly } from "../hooks/usePortalReadOnly";

export interface SchedulesViewProps {
  readonly schedules: readonly ScheduleRecord[];
  readonly scenarios: readonly ScenarioRecord[];
  readonly suites: readonly TestSuiteRecord[];
  readonly pipelines: readonly TestPipelineRecord[];
  readonly selectedEnvId: string;
  readonly selectedCheckout: string;
  readonly onRefresh: () => void;
  readonly onNotice: (msg: string) => void;
  readonly onError: (msg: string) => void;
}

export function SchedulesView(props: SchedulesViewProps) {
  const readOnly = usePortalReadOnly();
  const [name, setName] = useState("");
  const [targetKind, setTargetKind] = useState<"scenario" | "suite" | "pipeline">("scenario");
  const [targetId, setTargetId] = useState("");
  const [intervalText, setIntervalText] = useState("60");
  const intervalMinutes = Number(intervalText);
  const validInterval = Number.isInteger(intervalMinutes) && intervalMinutes >= 1 && intervalMinutes <= 43200;
  const [timezone, setTimezone] = useState("Europe/Warsaw");
  const [confirmTick, setConfirmTick] = useState(false);
  const [busy, setBusy] = useState(false);

  const options =
    targetKind === "scenario"
      ? props.scenarios.map((s) => ({ id: s.scenario_id, label: `${s.title} (${s.scenario_id})` }))
      : targetKind === "suite"
        ? props.suites.map((s) => ({ id: s.suite_id, label: `${s.name} (${s.suite_id})` }))
        : props.pipelines.map((p) => ({ id: p.pipeline_id, label: `${p.name} (${p.pipeline_id})` }));

  const handleCreate = async () => {
    const resolvedTarget = targetId || options[0]?.id || "";
    if (!name.trim() || !resolvedTarget || busy || !validInterval || !timezone.trim()) return;
    setBusy(true);
    try {
      const created = await testlabApi.createSchedule({
        name: name.trim(),
        target_kind: targetKind,
        target_id: resolvedTarget,
        environment_id: props.selectedEnvId || null,
        target_checkout: props.selectedCheckout || null,
        interval_minutes: intervalMinutes,
        timezone: timezone.trim(),
      });
      setName("");
      props.onNotice(`Zapisano harmonogram '${created.name}' (co ${created.interval_minutes} min).`);
      props.onRefresh();
    } catch (err) {
      props.onError(err instanceof Error ? `Błąd harmonogramu: ${err.message}` : "Błąd.");
    } finally {
      setBusy(false);
    }
  };

  const handleToggle = async (sch: ScheduleRecord) => {
    setBusy(true);
    try {
      await testlabApi.updateSchedule(sch.schedule_id, { enabled: !sch.enabled });
      props.onRefresh();
      props.onNotice(sch.enabled ? "Wstrzymano harmonogram." : "Wznowiono harmonogram.");
    } catch (error) {
      props.onError("Nie udało się zmienić harmonogramu. " + (error instanceof Error ? error.message : ""));
    } finally {
      setBusy(false);
    }
  };

  const handleTick = async () => {
    setBusy(true);
    try {
      const occs = await testlabApi.tickSchedules();
      props.onNotice(
        occs.length > 0
          ? `Harmonogram wykonał ${occs.length} zaległych wystąpień.`
          : "Brak terminów wymagających uruchomienia w tej chwili.",
      );
      props.onRefresh();
    } catch (error) {
      props.onError("Nie udało się uruchomić zaległych zadań. " + (error instanceof Error ? error.message : ""));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="tl-surface-card" data-testid="schedules-view">
      <div className="tl-surface-card__header">
        <div>
          <h2 className="tl-surface-card__title">
            <CalendarClock size={15} style={{ verticalAlign: "-2px", marginRight: 6 }} aria-hidden="true" />
            Harmonogramy cykliczne
          </h2>
          <p className="tl-surface-card__subtitle">
            Hub sprawdza termin każdego zadania i pomija powtórzenia po restarcie.
          </p>
        </div>
        {!readOnly && <button
          type="button"
          className="fm-button fm-button--secondary"
          style={{ paddingInline: 10, fontSize: 12 }}
          disabled={busy}
          onClick={() => setConfirmTick(true)}
        >
          <Play size={12} aria-hidden="true" />
          <span>Uruchom zaległe zadania</span>
        </button>}
      </div>

      {!readOnly && <>
        <ConfirmDialog
          open={confirmTick}
          title="Uruchomić zaległe zadania?"
          message="Hub sprawdzi terminy wszystkich aktywnych harmonogramów i doda zaległe zadania do kolejki."
          confirmLabel="Sprawdź i uruchom"
          onCancel={() => setConfirmTick(false)}
          onConfirm={() => { setConfirmTick(false); void handleTick(); }}
        />

        <div className="tl-form-grid" style={{ marginBottom: 12 }}>
          <div>
            <label htmlFor="schedule-name" className="tl-label">Nazwa harmonogramu</label>
            <input id="schedule-name"
              className="tl-input"
              placeholder="np. Nocna regresja master"
              value={name}
              onChange={(e) => setName(e.target.value)}
            />
          </div>
          <div>
            <label htmlFor="schedule-kind" className="tl-label">Typ celu</label>
            <select id="schedule-kind"
              className="tl-select"
              value={targetKind}
              onChange={(e) => {
                setTargetKind(e.target.value as "scenario" | "suite" | "pipeline");
                setTargetId("");
              }}
            >
              <option value="scenario">Scenariusz</option>
              <option value="suite">Zestaw</option>
              <option value="pipeline">Pipeline</option>
            </select>
          </div>
          <div>
            <label htmlFor="schedule-target" className="tl-label">Cel</label>
            <select id="schedule-target"
              className="tl-select"
              value={targetId || options[0]?.id || ""}
              onChange={(e) => setTargetId(e.target.value)}
            >
              {options.map((o) => (
                <option key={o.id} value={o.id}>{o.label}</option>
              ))}
            </select>
          </div>
          <div>
            <label htmlFor="schedule-interval" className="tl-label">Interwał (minuty)</label>
            <input id="schedule-interval"
              type="number"
              min={1}
              max={43200}
              className="tl-input"
              value={intervalText}
              aria-invalid={!validInterval}
              aria-describedby={validInterval ? undefined : "interval-error"}
              onChange={(e) => setIntervalText(e.target.value)}
            />
            {!validInterval && <p id="interval-error" className="tl-field-error">Podaj liczbę całkowitą od 1 do 43 200.</p>}
          </div>
          <div>
            <label htmlFor="schedule-zone" className="tl-label">Strefa czasowa</label>
            <input id="schedule-zone"
              className="tl-input"
              value={timezone}
              onChange={(e) => setTimezone(e.target.value)}
            />
          </div>
        </div>

        <p className="tl-surface-card__subtitle">
          Środowisko <code>{props.selectedEnvId || "domyślne"}</code> · Kopia robocza <code>{props.selectedCheckout}</code>
        </p>
        <button
          type="button"
          className="fm-button fm-button--primary"
          style={{ paddingInline: 12, marginBottom: 14 }}
          disabled={busy || !name.trim() || !validInterval || !timezone.trim() || options.length === 0}
          onClick={() => void handleCreate()}
        >
          <Plus size={13} aria-hidden="true" />
          <span>Dodaj harmonogram</span>
        </button>
      </>}

      {props.schedules.length === 0 ? (
        <p style={{ margin: 0, fontSize: 12, color: "var(--fm-text-muted)" }}>
          Brak skonfigurowanych harmonogramów.
        </p>
      ) : (
        <div className="tl-table-wrap tl-resources-table" role="region" aria-label="Zapisane harmonogramy" tabIndex={0}>
          <table className="tl-table">
            <thead>
              <tr>
                <th scope="col">Harmonogram</th>
                <th scope="col">Cel</th>
                <th scope="col">Interwał / Strefa</th>
                <th scope="col">Następne uruchomienie</th>
                <th scope="col">Stan</th>
              </tr>
            </thead>
            <tbody>
              {props.schedules.map((sch) => (
                <tr key={sch.schedule_id}>
                  <td>
                    <strong>{sch.name}</strong>
                    {sch.target_checkout ? (
                      <div style={{ fontSize: 11, color: "var(--fm-text-muted)" }}>
                        Kopia robocza · <code>{sch.target_checkout}</code>
                      </div>
                    ) : null}
                  </td>
                  <td><code>{sch.target_kind}:{sch.target_id}</code></td>
                  <td>co {sch.interval_minutes} min ({sch.timezone})</td>
                  <td style={{ fontFamily: "var(--fm-font-mono)", fontSize: 11 }}>{sch.next_run_at}</td>
                  <td>
                    {readOnly ? (
                      <span className={`tl-pill ${sch.enabled ? "tl-pill--ok" : ""}`}>
                        {sch.enabled ? "Aktywny" : "Wstrzymany"}
                      </span>
                    ) : <button
                      type="button"
                      className={`tl-pill ${sch.enabled ? "tl-pill--ok" : ""}`}
                      style={{ cursor: "pointer" }}
                      aria-label={"Harmonogram " + sch.name}
                      aria-pressed={sch.enabled}
                      disabled={busy}
                      onClick={() => void handleToggle(sch)}
                    >
                      {sch.enabled ? "Aktywny" : "Wstrzymany"}
                    </button>}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </div>
  );
}

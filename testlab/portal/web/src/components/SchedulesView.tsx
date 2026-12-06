import { CalendarClock, Play, Plus } from "lucide-react";
import { useState } from "react";

import type {
  ScenarioRecord,
  ScheduleRecord,
  TestPipelineRecord,
  TestSuiteRecord,
} from "@testlab/contracts";
import { testlabApi } from "../api/client";

export interface SchedulesViewProps {
  readonly schedules: readonly ScheduleRecord[];
  readonly scenarios: readonly ScenarioRecord[];
  readonly suites: readonly TestSuiteRecord[];
  readonly pipelines: readonly TestPipelineRecord[];
  readonly selectedEnvId: string;
  readonly selectedCheckout: string;
  readonly onRefresh: () => void;
  readonly onNotice: (msg: string) => void;
}

export function SchedulesView(props: SchedulesViewProps) {
  const [name, setName] = useState("");
  const [targetKind, setTargetKind] = useState<"scenario" | "suite" | "pipeline">("scenario");
  const [targetId, setTargetId] = useState("");
  const [intervalMinutes, setIntervalMinutes] = useState(60);
  const [timezone, setTimezone] = useState("Europe/Warsaw");
  const [busy, setBusy] = useState(false);

  const options =
    targetKind === "scenario"
      ? props.scenarios.map((s) => ({ id: s.scenario_id, label: `${s.title} (${s.scenario_id})` }))
      : targetKind === "suite"
        ? props.suites.map((s) => ({ id: s.suite_id, label: `${s.name} (${s.suite_id})` }))
        : props.pipelines.map((p) => ({ id: p.pipeline_id, label: `${p.name} (${p.pipeline_id})` }));

  const handleCreate = async () => {
    const resolvedTarget = targetId || options[0]?.id || "";
    if (!name.trim() || !resolvedTarget || busy) return;
    setBusy(true);
    try {
      const created = await testlabApi.createSchedule({
        name: name.trim(),
        target_kind: targetKind,
        target_id: resolvedTarget,
        environment_id: props.selectedEnvId || null,
        target_checkout: props.selectedCheckout || null,
        interval_minutes: intervalMinutes,
        timezone,
      });
      setName("");
      props.onNotice(`Zapisano harmonogram '${created.name}' (co ${created.interval_minutes} min).`);
      props.onRefresh();
    } catch (err) {
      props.onNotice(err instanceof Error ? `Błąd harmonogramu: ${err.message}` : "Błąd.");
    } finally {
      setBusy(false);
    }
  };

  const handleToggle = async (sch: ScheduleRecord) => {
    setBusy(true);
    try {
      await testlabApi.updateSchedule(sch.schedule_id, { enabled: !sch.enabled });
      props.onRefresh();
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
            Klucz logicznego wystąpienia chroni przed duplikatami po restarcie portalu oraz nakładaniem się aktywnych zadań.
          </p>
        </div>
        <button
          type="button"
          className="fm-button fm-button--secondary"
          style={{ paddingInline: 10, fontSize: 12 }}
          disabled={busy}
          onClick={() => void handleTick()}
        >
          <Play size={12} aria-hidden="true" />
          <span>Sprawdź terminy teraz</span>
        </button>
      </div>

      <div className="tl-form-grid" style={{ marginBottom: 12 }}>
        <div>
          <label className="tl-label">Nazwa harmonogramu</label>
          <input
            className="tl-input"
            placeholder="np. Nocna regresja master"
            value={name}
            onChange={(e) => setName(e.target.value)}
          />
        </div>
        <div>
          <label className="tl-label">Typ celu</label>
          <select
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
          <label className="tl-label">Cel</label>
          <select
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
          <label className="tl-label">Interwał (minuty)</label>
          <input
            type="number"
            min={1}
            max={43200}
            className="tl-input"
            value={intervalMinutes}
            onChange={(e) => setIntervalMinutes(Math.max(1, Number(e.target.value) || 60))}
          />
        </div>
        <div>
          <label className="tl-label">Strefa czasowa</label>
          <input
            className="tl-input"
            value={timezone}
            onChange={(e) => setTimezone(e.target.value)}
          />
        </div>
      </div>

      <button
        type="button"
        className="fm-button fm-button--primary"
        style={{ paddingInline: 12, marginBottom: 14 }}
        disabled={busy || !name.trim() || options.length === 0}
        onClick={() => void handleCreate()}
      >
        <Plus size={13} aria-hidden="true" />
        <span>Dodaj harmonogram</span>
      </button>

      {props.schedules.length === 0 ? (
        <p style={{ margin: 0, fontSize: 12, color: "var(--fm-text-muted)" }}>
          Brak skonfigurowanych harmonogramów.
        </p>
      ) : (
        <table className="tl-table">
          <thead>
            <tr>
              <th>Harmonogram</th>
              <th>Cel</th>
              <th>Interwał / Strefa</th>
              <th>Następne uruchomienie</th>
              <th>Stan</th>
            </tr>
          </thead>
          <tbody>
            {props.schedules.map((sch) => (
              <tr key={sch.schedule_id}>
                <td>
                  <strong>{sch.name}</strong>
                  {sch.target_checkout ? (
                    <div style={{ fontSize: 11, color: "var(--fm-text-muted)" }}>
                      checkout: <code>{sch.target_checkout}</code>
                    </div>
                  ) : null}
                </td>
                <td><code>{sch.target_kind}:{sch.target_id}</code></td>
                <td>co {sch.interval_minutes} min ({sch.timezone})</td>
                <td style={{ fontFamily: "var(--fm-font-mono)", fontSize: 11 }}>{sch.next_run_at}</td>
                <td>
                  <button
                    type="button"
                    className={`tl-pill ${sch.enabled ? "tl-pill--ok" : ""}`}
                    style={{ cursor: "pointer" }}
                    onClick={() => void handleToggle(sch)}
                  >
                    {sch.enabled ? "Aktywny" : "Wstrzymany"}
                  </button>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
    </div>
  );
}

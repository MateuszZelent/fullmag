import { GitMerge, Play, Plus, Trash2, Workflow } from "lucide-react";
import { useState } from "react";

import type {
  EnvironmentRecord,
  NodeBuildInventorySnapshot,
  PipelineRunRecord,
  ProvisionerCheckoutInfo,
  ProvisionSlotRecord,
  RunnerNodeRecord,
  ScenarioRecord,
  SuiteRunRecord,
  TestPipelineRecord,
  TestSuiteRecord,
} from "@testlab/contracts";
import { testlabApi, type RemoteStatusResponse } from "../api/client";
import { usePortalReadOnly } from "../hooks/usePortalReadOnly";
import {
  buildTargetRevisionPayload,
  targetRevisionIssue,
  formatUtcDateTime,
  shortSha,
  testLevelLabel,
  verdictLabelPl,
  type TargetRevisionSelection,
} from "../model/v2Helpers";
import { TargetRevisionBar } from "./TargetRevisionBar";

export interface SuitesPipelinesViewProps {
  readonly scenarios: readonly ScenarioRecord[];
  readonly suites: readonly TestSuiteRecord[];
  readonly suiteRuns: readonly SuiteRunRecord[];
  readonly pipelines: readonly TestPipelineRecord[];
  readonly pipelineRuns: readonly PipelineRunRecord[];
  readonly environments: readonly EnvironmentRecord[];
  readonly selectedEnvId: string;
  readonly onSelectEnvironment: (envId: string) => void;
  readonly targetRevision: TargetRevisionSelection;
  readonly onChangeTargetRevision: (next: TargetRevisionSelection) => void;
  readonly remoteStatus: RemoteStatusResponse | null;
  readonly syncingRemote: boolean;
  readonly onSyncRemote: () => void;
  readonly nodes: readonly RunnerNodeRecord[];
  readonly checkouts: readonly ProvisionerCheckoutInfo[];
  readonly provisionSlots?: readonly ProvisionSlotRecord[];
  readonly buildInventories?: readonly NodeBuildInventorySnapshot[];
  readonly onRefresh: () => void;
  readonly onOpenRun: (labRunId: string) => void;
  readonly onNotice: (msg: string) => void;
  readonly onError: (msg: string) => void;
}

interface DraftStageRow {
  readonly id: string;
  readonly name: string;
  readonly suiteId: string;
  readonly dependsOnPrev: boolean;
  readonly required: boolean;
}

export function SuitesPipelinesView(props: SuitesPipelinesViewProps) {
  const readOnly = usePortalReadOnly();
  const [suiteName, setSuiteName] = useState("");
  const [suiteDesc, setSuiteDesc] = useState("");
  const [selectedScenarioIds, setSelectedScenarioIds] = useState<string[]>([]);
  const [pipeName, setPipeName] = useState("");
  const [stageRows, setStageRows] = useState<readonly DraftStageRow[]>([
    { id: "stage_1", name: "Etap 1 · Smoke / Jednostkowe", suiteId: "", dependsOnPrev: false, required: true },
    { id: "stage_2", name: "Etap 2 · Regresja", suiteId: "", dependsOnPrev: true, required: true },
  ]);
  const [busy, setBusy] = useState(false);

  const toggleScenario = (sid: string) => {
    setSelectedScenarioIds((prev) =>
      prev.includes(sid) ? prev.filter((id) => id !== sid) : [...prev, sid],
    );
  };

  const handleCreateSuite = async () => {
    if (!suiteName.trim() || selectedScenarioIds.length === 0 || busy) return;
    setBusy(true);
    try {
      const created = await testlabApi.createSuite({
        name: suiteName.trim(),
        description: suiteDesc.trim(),
        scenario_ids: selectedScenarioIds,
      });
      setSuiteName("");
      setSuiteDesc("");
      setSelectedScenarioIds([]);
      props.onNotice(`Utworzono zestaw '${created.name}' (${created.scenario_ids.length} scenariuszy).`);
      props.onRefresh();
    } catch (err) {
      props.onError(err instanceof Error ? `Błąd tworzenia zestawu: ${err.message}` : "Błąd zestawu.");
    } finally {
      setBusy(false);
    }
  };

  const handleRunSuite = async (suite: TestSuiteRecord) => {
    setBusy(true);
    try {
      const issue = targetRevisionIssue(props.targetRevision, props.checkouts);
      if (issue) return props.onError(issue);
      const revPayload = buildTargetRevisionPayload(props.targetRevision, props.checkouts);
      const res = await testlabApi.runSuite(suite.suite_id, {
        environment_id: props.selectedEnvId || null,
        ...revPayload,
      });
      const pinInfo = res.suite_run?.target_commit
        ? ` @ ${shortSha(res.suite_run.target_commit)}`
        : "";
      props.onNotice(
        `Zlecono zestaw '${suite.name}'${pinInfo} (${res.runs.length} zamrożonych wykonań).`,
      );
      props.onRefresh();
      if (res.runs[0]) props.onOpenRun(res.runs[0].lab_run_id);
    } catch (err) {
      props.onError(err instanceof Error ? `Błąd uruchomienia zestawu: ${err.message}` : "Błąd.");
    } finally {
      setBusy(false);
    }
  };

  const handleAddStageRow = () => {
    const nextNum = stageRows.length + 1;
    setStageRows((prev) => [
      ...prev,
      {
        id: `stage_${nextNum}`,
        name: `Etap ${nextNum}`,
        suiteId: "",
        dependsOnPrev: prev.length > 0,
        required: true,
      },
    ]);
  };

  const handleCreatePipeline = async () => {
    const activeStages = stageRows.filter((st) => st.suiteId);
    if (!pipeName.trim() || activeStages.length === 0 || busy) return;
    setBusy(true);
    try {
      const stages = activeStages.map((st, idx) => ({
        stage_id: `stage_${idx + 1}`,
        name: st.name.trim() || `Etap ${idx + 1}`,
        suite_id: st.suiteId,
        depends_on: idx > 0 && st.dependsOnPrev ? [`stage_${idx}`] : [],
        required: st.required,
      }));
      const created = await testlabApi.createPipeline({
        name: pipeName.trim(),
        stages,
      });
      setPipeName("");
      props.onNotice(`Utworzono pipeline '${created.name}' (${created.stages.length} etapów).`);
      props.onRefresh();
    } catch (err) {
      props.onError(err instanceof Error ? `Błąd pipeline'u: ${err.message}` : "Błąd.");
    } finally {
      setBusy(false);
    }
  };

  const handleRunPipeline = async (pipe: TestPipelineRecord) => {
    setBusy(true);
    try {
      const issue = targetRevisionIssue(props.targetRevision, props.checkouts);
      if (issue) return props.onError(issue);
      const revPayload = buildTargetRevisionPayload(props.targetRevision, props.checkouts);
      const res = await testlabApi.startPipelineRun(pipe.pipeline_id, {
        environment_id: props.selectedEnvId || null,
        target_ref_kind: revPayload.target_ref_kind,
        target_ref: revPayload.target_ref,
        target_commit: revPayload.target_commit,
        target_checkout: revPayload.target_checkout,
        target_node_id: revPayload.target_node_id,
        target_dirty: revPayload.target_dirty,
        force_rerun: revPayload.force_rerun,
      });
      props.onNotice(
        `Uruchomiono pipeline '${pipe.name}' (${res.pipeline_run.pipeline_run_id}${res.pipeline_run.target_commit ? ` @ ${shortSha(res.pipeline_run.target_commit)}` : ""}).`,
      );
      props.onRefresh();
      if (res.pipeline_run.run_ids[0]) props.onOpenRun(res.pipeline_run.run_ids[0]);
    } catch (err) {
      props.onError(err instanceof Error ? `Błąd startu pipeline'u: ${err.message}` : "Błąd.");
    } finally {
      setBusy(false);
    }
  };

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 14 }} data-testid="suites-pipelines-view">
      {/* Shared Target Revision Bar for all campaign launches */}
      <div className="tl-surface-card">
        <div style={{ marginBottom: 8 }}>
          <h2 className="tl-surface-card__title">Rewizja docelowa dla zestawów i pipeline’ów</h2>
          <p className="tl-surface-card__subtitle">
            Gałąź lub <code>origin/master</code> rozwiązuje się raz przy zleceniu kampanii; wszystkie dzieci dziedziczą ten sam SHA i zamrożone wersje scenariuszy.
          </p>
        </div>
        <TargetRevisionBar
          value={props.targetRevision}
          onChange={props.onChangeTargetRevision}
          remoteStatus={props.remoteStatus}
          syncingRemote={props.syncingRemote}
          onSyncRemote={props.onSyncRemote}
          nodes={props.nodes}
          checkouts={props.checkouts}
          provisionSlots={props.provisionSlots}
          buildInventories={props.buildInventories}
          environments={props.environments}
          selectedEnvironmentId={props.selectedEnvId}
          onSelectEnvironment={props.onSelectEnvironment}
          showLaneSelector
          compact
        />
      </div>

      {/* Suites */}
      <div className="tl-surface-card">
        <div className="tl-surface-card__header">
          <div>
            <h2 className="tl-surface-card__title">Zestawy testów (Smoke / Regresja / Brama PR)</h2>
            <p className="tl-surface-card__subtitle">
              {readOnly ? "Zestawy grupują scenariusze w kampanie o stałym składzie." :
                "Łącz scenariusze z katalogu (jednostkowe, kontraktowe, fizyczne, UI) w kampanie z zamrożonym składem."}
            </p>
          </div>
        </div>

        {!readOnly && <>
          <div className="tl-form-grid" style={{ marginBottom: 10 }}>
            <div>
              <label htmlFor="suite-name" className="tl-label">Nazwa zestawu</label>
              <input id="suite-name"
                className="tl-input"
                placeholder="np. Smoke Fullmag (Kontrakty + UI + FDM)"
                value={suiteName}
                onChange={(e) => setSuiteName(e.target.value)}
              />
            </div>
            <div>
              <label htmlFor="suite-desc" className="tl-label">Opis</label>
              <input id="suite-desc"
                className="tl-input"
                placeholder="Zakres zestawu"
                value={suiteDesc}
                onChange={(e) => setSuiteDesc(e.target.value)}
              />
            </div>
          </div>

          <div style={{ display: "flex", flexWrap: "wrap", gap: 6, marginBottom: 10 }}>
            {props.scenarios.map((s) => {
              const active = selectedScenarioIds.includes(s.scenario_id);
              return (
                <button
                  key={s.scenario_id}
                  type="button"
                  className={`tl-pill ${active ? "tl-pill--ui" : ""}`}
                  style={{ cursor: "pointer" }}
                  aria-pressed={active}
                  onClick={() => toggleScenario(s.scenario_id)}
                >
                  {active ? "✓ " : "+ "}
                  {s.scenario_id} ({testLevelLabel(s.test_level)})
                </button>
              );
            })}
          </div>

          <button
            type="button"
            className="fm-button fm-button--primary"
            style={{ paddingInline: 12, marginBottom: 14 }}
            disabled={busy || !suiteName.trim() || selectedScenarioIds.length === 0}
            onClick={() => void handleCreateSuite()}
          >
            <Plus size={13} aria-hidden="true" />
            <span>Zapisz zestaw ({selectedScenarioIds.length})</span>
          </button>
        </>}

        {props.suites.length > 0 ? (
          <div className="tl-table-wrap tl-resources-table" tabIndex={0} role="region" aria-label="Zestawy testów" style={{ marginBottom: 14 }}>
            <table className="tl-table">
              <thead>
                <tr>
                  <th scope="col">Zestaw</th>
                  <th scope="col">Wersja</th>
                  <th scope="col">Scenariusze</th>
                  {!readOnly && <th scope="col">Akcja</th>}
                </tr>
              </thead>
              <tbody>
                {props.suites.map((suite) => (
                  <tr key={suite.suite_id}>
                    <td>
                      <strong>{suite.name}</strong>
                      <div style={{ fontSize: 11, color: "var(--fm-text-muted)" }}>{suite.suite_id}</div>
                    </td>
                    <td><code>v{suite.version_number}</code></td>
                    <td style={{ fontFamily: "var(--fm-font-mono)", fontSize: 11 }}>
                      {suite.scenario_ids.join(", ")}
                    </td>
                    {!readOnly && <td>
                      <button
                        type="button"
                        className="fm-button fm-button--secondary"
                        style={{ minHeight: 26, paddingInline: 10, fontSize: 11 }}
                        disabled={busy}
                        onClick={() => void handleRunSuite(suite)}
                      >
                        <Play size={11} aria-hidden="true" />
                        <span>Uruchom zestaw</span>
                      </button>
                    </td>}
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        ) : readOnly && <p className="tl-surface-card__subtitle">Brak zapisanych zestawów.</p>}

        {props.suiteRuns.length > 0 ? (
          <>
            <h4 className="tl-section-kicker">Wykonania zestawów ({props.suiteRuns.length})</h4>
            <div className="tl-table-wrap tl-resources-table" tabIndex={0} role="region" aria-label="Uruchomienia zestawów">
              <table className="tl-table" data-testid="suite-runs-table">
                <thead>
                  <tr>
                    <th scope="col">ID kampanii</th>
                    <th scope="col">Zestaw</th>
                    <th scope="col">Rewizja / SHA</th>
                    <th scope="col">Skład (PASS / FAIL / INC)</th>
                    <th scope="col">Werdykt</th>
                    <th scope="col">Utworzono (UTC)</th>
                  </tr>
                </thead>
                <tbody>
                  {props.suiteRuns.map((sr) => (
                    <tr key={sr.suite_run_id}>
                      <td><code>{sr.suite_run_id}</code></td>
                      <td><code>{sr.suite_id}@v{sr.suite_version}</code></td>
                      <td style={{ fontFamily: "var(--fm-font-mono)", fontSize: 11 }}>
                        {shortSha(sr.target_commit)}
                        {sr.target_ref ? ` · ${sr.target_ref}` : ""}
                        {sr.target_dirty ? " · DIRTY" : ""}
                      </td>
                      <td style={{ fontFamily: "var(--fm-font-mono)", fontSize: 11 }}>
                        {sr.passed_count} / {sr.failed_count} / {sr.incomplete_count} (łącznie {sr.total_count})
                      </td>
                      <td>
                        <span
                          className={`tl-pill ${
                            sr.verdict === "passed"
                              ? "tl-pill--ok"
                              : sr.verdict === "failed" || sr.verdict === "infra_error"
                                ? "tl-pill--danger"
                                : "tl-pill--warn"
                          }`}
                        >
                          {verdictLabelPl(sr.verdict, sr.status)}
                        </span>
                      </td>
                      <td style={{ fontFamily: "var(--fm-font-mono)", fontSize: 11 }}>
                        {formatUtcDateTime(sr.created_at)}
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          </>
        ) : null}
      </div>

      {/* Multi-stage Pipelines (dynamic N stages) */}
      <div className="tl-surface-card">
        <div className="tl-surface-card__header">
          <div>
            <h2 className="tl-surface-card__title">
              <Workflow size={15} style={{ verticalAlign: "-2px", marginRight: 6 }} aria-hidden="true" />
              Pipeline’y wieloetapowe (N etapów z zamrożonym składem i bramkowaniem)
            </h2>
            <p className="tl-surface-card__subtitle">
              Każdy wymagany etap musi mieć wynik każdego zamrożonego przypadku. Brakujący lub pusty wymagany etap blokuje zaliczenie (fail-closed).
            </p>
          </div>
        </div>

        {!readOnly && <>
          <div className="tl-field" style={{ maxWidth: 420, marginBottom: 10 }}>
            <label htmlFor="pipeline-name" className="tl-label">Nazwa pipeline’u</label>
            <input id="pipeline-name"
              className="tl-input"
              placeholder="np. Brama wydaniowa master (Unit → UI → Fizyka)"
              value={pipeName}
              onChange={(e) => setPipeName(e.target.value)}
            />
          </div>

          <div style={{ display: "flex", flexDirection: "column", gap: 8, marginBottom: 10 }}>
            {stageRows.map((row, idx) => (
              <div key={row.id} className="tl-pipeline-stage-draft-row">
                <span className="tl-pill tl-pill--mono">Etap {idx + 1}</span>
                <input
                  className="tl-input"
                  style={{ flex: "1 1 180px" }}
                  aria-label={`Nazwa etapu ${idx + 1}`}
                  value={row.name}
                  onChange={(e) =>
                    setStageRows((prev) =>
                      prev.map((r, i) => (i === idx ? { ...r, name: e.target.value } : r)),
                    )
                  }
                />
                <select
                  className="tl-select"
                  style={{ flex: "1 1 200px" }}
                  aria-label={`Zestaw dla etapu ${idx + 1}`}
                  value={row.suiteId}
                  onChange={(e) =>
                    setStageRows((prev) =>
                      prev.map((r, i) => (i === idx ? { ...r, suiteId: e.target.value } : r)),
                    )
                  }
                >
                  <option value="">Wybierz zestaw…</option>
                  {props.suites.map((s) => (
                    <option key={s.suite_id} value={s.suite_id}>{s.name}</option>
                  ))}
                </select>
                {idx > 0 ? (
                  <label className="tl-inline-checkbox">
                    <input
                      type="checkbox"
                      checked={row.dependsOnPrev}
                      onChange={(e) =>
                        setStageRows((prev) =>
                          prev.map((r, i) => (i === idx ? { ...r, dependsOnPrev: e.target.checked } : r)),
                        )
                      }
                    />
                    <span>Po etapie {idx}</span>
                  </label>
                ) : null}
                <label className="tl-inline-checkbox">
                  <input
                    type="checkbox"
                    checked={row.required}
                    onChange={(e) =>
                      setStageRows((prev) =>
                        prev.map((r, i) => (i === idx ? { ...r, required: e.target.checked } : r)),
                      )
                    }
                  />
                  <span>Wymagany</span>
                </label>
                {stageRows.length > 1 ? (
                  <button
                    type="button"
                    className="fm-button fm-button--ghost"
                    style={{ minHeight: 28, paddingInline: 6 }}
                    aria-label={`Usuń etap ${idx + 1}`}
                    onClick={() => setStageRows((prev) => prev.filter((_, i) => i !== idx))}
                  >
                    <Trash2 size={13} aria-hidden="true" />
                  </button>
                ) : null}
              </div>
            ))}
          </div>

          <div className="tl-card-actions-row" style={{ marginBottom: 14 }}>
            <button
              type="button"
              className="fm-button fm-button--secondary"
              style={{ paddingInline: 10, fontSize: 12 }}
              onClick={handleAddStageRow}
            >
              <Plus size={13} aria-hidden="true" />
              <span>Dodaj kolejny etap</span>
            </button>
            <button
              type="button"
              className="fm-button fm-button--primary"
              style={{ paddingInline: 12 }}
              disabled={busy || !pipeName.trim() || !stageRows.some((s) => s.suiteId)}
              onClick={() => void handleCreatePipeline()}
            >
              <GitMerge size={13} aria-hidden="true" />
              <span>Zapisz pipeline</span>
            </button>
          </div>
        </>}

        {props.pipelines.length > 0 ? (
          <div className="tl-table-wrap tl-resources-table" tabIndex={0} role="region" aria-label="Potoki testowe" style={{ marginBottom: 14 }}>
            <table className="tl-table">
              <thead>
                <tr>
                  <th scope="col">Pipeline</th>
                  <th scope="col">Etapy</th>
                  {!readOnly && <th scope="col">Akcja</th>}
                </tr>
              </thead>
              <tbody>
                {props.pipelines.map((p) => (
                  <tr key={p.pipeline_id}>
                    <td>
                      <strong>{p.name}</strong> <code>v{p.version_number}</code>
                    </td>
                    <td style={{ fontSize: 12 }}>
                      {p.stages
                        .map(
                          (st) =>
                            `${st.name}${st.depends_on.length ? ` (po: ${st.depends_on.join(",")})` : ""}`,
                        )
                        .join(" → ")}
                    </td>
                    {!readOnly && <td>
                      <button
                        type="button"
                        className="fm-button fm-button--primary"
                        style={{ minHeight: 26, paddingInline: 10, fontSize: 11 }}
                        disabled={busy}
                        onClick={() => void handleRunPipeline(p)}
                      >
                        <Play size={11} aria-hidden="true" />
                        <span>Uruchom</span>
                      </button>
                    </td>}
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        ) : readOnly && <p className="tl-surface-card__subtitle">Brak zapisanych potoków.</p>}

        {props.pipelineRuns.length > 0 ? (
          <>
            <h4 className="tl-section-kicker">Wykonania pipeline’ów ({props.pipelineRuns.length})</h4>
            <div className="tl-table-wrap tl-resources-table" tabIndex={0} role="region" aria-label="Uruchomienia potoków">
              <table className="tl-table">
                <thead>
                  <tr>
                    <th scope="col">ID</th>
                    <th scope="col">Pipeline</th>
                    <th scope="col">Rewizja / SHA</th>
                    <th scope="col">Status / Werdykt</th>
                    <th scope="col">Etapy</th>
                  </tr>
                </thead>
                <tbody>
                  {props.pipelineRuns.map((pr) => (
                    <tr key={pr.pipeline_run_id}>
                      <td><code>{pr.pipeline_run_id}</code></td>
                      <td><code>{pr.pipeline_id}@v{pr.pipeline_version}</code></td>
                      <td style={{ fontFamily: "var(--fm-font-mono)", fontSize: 11 }}>
                        {shortSha(pr.target_commit)}
                        {pr.target_ref ? ` · ${pr.target_ref}` : ""}
                      </td>
                      <td>
                        <span
                          className={`tl-pill ${
                            pr.verdict === "passed"
                              ? "tl-pill--ok"
                              : pr.verdict === "failed"
                                ? "tl-pill--danger"
                                : "tl-pill--warn"
                          }`}
                        >
                          {verdictLabelPl(pr.verdict, pr.status)}
                        </span>
                      </td>
                      <td>
                        <div style={{ display: "flex", flexWrap: "wrap", gap: 6 }}>
                          {pr.stages.map((st) => (
                            <span
                              key={st.stage_id}
                              className={`tl-pill ${
                                st.status === "passed"
                                  ? "tl-pill--ok"
                                  : st.status === "failed" || st.status === "blocked"
                                    ? "tl-pill--danger"
                                    : "tl-pill--warn"
                              }`}
                              title={st.blocked_reason ?? ""}
                            >
                              {st.name}: {st.status}
                            </span>
                          ))}
                        </div>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          </>
        ) : null}
      </div>
    </div>
  );
}

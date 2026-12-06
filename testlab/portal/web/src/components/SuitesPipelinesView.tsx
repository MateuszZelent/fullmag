import { GitMerge, Play, Plus, Workflow } from "lucide-react";
import { useState } from "react";

import type {
  PipelineRunRecord,
  ScenarioRecord,
  TestPipelineRecord,
  TestSuiteRecord,
} from "@testlab/contracts";
import { testlabApi } from "../api/client";

export interface SuitesPipelinesViewProps {
  readonly scenarios: readonly ScenarioRecord[];
  readonly suites: readonly TestSuiteRecord[];
  readonly pipelines: readonly TestPipelineRecord[];
  readonly pipelineRuns: readonly PipelineRunRecord[];
  readonly selectedEnvId: string;
  readonly selectedCheckout: string;
  readonly onRefresh: () => void;
  readonly onOpenRun: (labRunId: string) => void;
  readonly onNotice: (msg: string) => void;
}

export function SuitesPipelinesView(props: SuitesPipelinesViewProps) {
  const [suiteName, setSuiteName] = useState("");
  const [suiteDesc, setSuiteDesc] = useState("");
  const [selectedScenarioIds, setSelectedScenarioIds] = useState<string[]>([]);
  const [pipeName, setPipeName] = useState("");
  const [stage1Name, setStage1Name] = useState("Etap 1 · Smoke");
  const [stage1SuiteId, setStage1SuiteId] = useState("");
  const [stage2Name, setStage2Name] = useState("Etap 2 · Regresja");
  const [stage2SuiteId, setStage2SuiteId] = useState("");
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
      props.onNotice(err instanceof Error ? `Błąd tworzenia zestawu: ${err.message}` : "Błąd zestawu.");
    } finally {
      setBusy(false);
    }
  };

  const handleRunSuite = async (suite: TestSuiteRecord) => {
    setBusy(true);
    try {
      const res = await testlabApi.runSuite(suite.suite_id, {
        environment_id: props.selectedEnvId || null,
        target_checkout: props.selectedCheckout || null,
      });
      props.onNotice(`Zlecono zestaw '${suite.name}' (${res.runs.length} wykonań).`);
      props.onRefresh();
      if (res.runs[0]) props.onOpenRun(res.runs[0].lab_run_id);
    } catch (err) {
      props.onNotice(err instanceof Error ? `Błąd uruchomienia zestawu: ${err.message}` : "Błąd.");
    } finally {
      setBusy(false);
    }
  };

  const handleCreatePipeline = async () => {
    if (!pipeName.trim() || !stage1SuiteId || busy) return;
    setBusy(true);
    try {
      const stages = [
        {
          stage_id: "stage_1",
          name: stage1Name.trim() || "Etap 1",
          suite_id: stage1SuiteId,
          depends_on: [] as string[],
          required: true,
        },
        ...(stage2SuiteId
          ? [
              {
                stage_id: "stage_2",
                name: stage2Name.trim() || "Etap 2",
                suite_id: stage2SuiteId,
                depends_on: ["stage_1"],
                required: true,
              },
            ]
          : []),
      ];
      const created = await testlabApi.createPipeline({
        name: pipeName.trim(),
        stages,
      });
      setPipeName("");
      props.onNotice(`Utworzono pipeline '${created.name}' (${created.stages.length} etapów).`);
      props.onRefresh();
    } catch (err) {
      props.onNotice(err instanceof Error ? `Błąd pipeline'u: ${err.message}` : "Błąd.");
    } finally {
      setBusy(false);
    }
  };

  const handleRunPipeline = async (pipe: TestPipelineRecord) => {
    setBusy(true);
    try {
      const res = await testlabApi.startPipelineRun(pipe.pipeline_id, {
        environment_id: props.selectedEnvId || null,
        target_checkout: props.selectedCheckout || null,
      });
      props.onNotice(`Uruchomiono pipeline '${pipe.name}' (${res.pipeline_run.pipeline_run_id}).`);
      props.onRefresh();
      if (res.pipeline_run.run_ids[0]) props.onOpenRun(res.pipeline_run.run_ids[0]);
    } catch (err) {
      props.onNotice(err instanceof Error ? `Błąd startu pipeline'u: ${err.message}` : "Błąd.");
    } finally {
      setBusy(false);
    }
  };

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 14 }} data-testid="suites-pipelines-view">
      {/* Suites */}
      <div className="tl-surface-card">
        <div className="tl-surface-card__header">
          <div>
            <h2 className="tl-surface-card__title">Zestawy testów (Smoke / Regresja)</h2>
            <p className="tl-surface-card__subtitle">
              Łącz scenariusze <code>solver_headless</code> oraz <code>ui</code> w powtarzalne zestawy uruchamiane z portalu, harmonogramu lub CI.
            </p>
          </div>
        </div>

        <div className="tl-form-grid" style={{ marginBottom: 10 }}>
          <div>
            <label className="tl-label">Nazwa zestawu</label>
            <input
              className="tl-input"
              placeholder="np. Smoke Fullmag (UI + Solver)"
              value={suiteName}
              onChange={(e) => setSuiteName(e.target.value)}
            />
          </div>
          <div>
            <label className="tl-label">Opis</label>
            <input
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
                onClick={() => toggleScenario(s.scenario_id)}
              >
                {active ? "✓ " : "+ "}
                {s.scenario_id} ({s.mode === "ui" ? "UI" : "Solver"})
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

        {props.suites.length > 0 ? (
          <table className="tl-table">
            <thead>
              <tr>
                <th>Zestaw</th>
                <th>Wersja</th>
                <th>Scenariusze</th>
                <th>Akcja</th>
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
                  <td>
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
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        ) : null}
      </div>

      {/* Multi-stage Pipelines */}
      <div className="tl-surface-card">
        <div className="tl-surface-card__header">
          <div>
            <h2 className="tl-surface-card__title">
              <Workflow size={15} style={{ verticalAlign: "-2px", marginRight: 6 }} aria-hidden="true" />
              Pipeline’y wieloetapowe (z zależnościami i bramkowaniem)
            </h2>
            <p className="tl-surface-card__subtitle">
              Etapy zależne startują wyłącznie po zaliczeniu wymaganych etapów poprzednich. Portal odrzuca cykle zależności.
            </p>
          </div>
        </div>

        <div className="tl-form-grid" style={{ marginBottom: 10 }}>
          <div>
            <label className="tl-label">Nazwa pipeline’u</label>
            <input
              className="tl-input"
              placeholder="np. Brama wydaniowa master"
              value={pipeName}
              onChange={(e) => setPipeName(e.target.value)}
            />
          </div>
          <div>
            <label className="tl-label">Etap 1 (wymagany)</label>
            <div style={{ display: "flex", gap: 6 }}>
              <input
                className="tl-input"
                style={{ flex: 1 }}
                value={stage1Name}
                onChange={(e) => setStage1Name(e.target.value)}
              />
              <select
                className="tl-select"
                style={{ flex: 1 }}
                value={stage1SuiteId}
                onChange={(e) => setStage1SuiteId(e.target.value)}
              >
                <option value="">Wybierz zestaw…</option>
                {props.suites.map((s) => (
                  <option key={s.suite_id} value={s.suite_id}>{s.name}</option>
                ))}
              </select>
            </div>
          </div>
          <div>
            <label className="tl-label">Etap 2 (zależy od Etapu 1 — opcjonalny)</label>
            <div style={{ display: "flex", gap: 6 }}>
              <input
                className="tl-input"
                style={{ flex: 1 }}
                value={stage2Name}
                onChange={(e) => setStage2Name(e.target.value)}
              />
              <select
                className="tl-select"
                style={{ flex: 1 }}
                value={stage2SuiteId}
                onChange={(e) => setStage2SuiteId(e.target.value)}
              >
                <option value="">Brak</option>
                {props.suites.map((s) => (
                  <option key={s.suite_id} value={s.suite_id}>{s.name}</option>
                ))}
              </select>
            </div>
          </div>
        </div>

        <button
          type="button"
          className="fm-button fm-button--primary"
          style={{ paddingInline: 12, marginBottom: 14 }}
          disabled={busy || !pipeName.trim() || !stage1SuiteId}
          onClick={() => void handleCreatePipeline()}
        >
          <GitMerge size={13} aria-hidden="true" />
          <span>Zapisz pipeline</span>
        </button>

        {props.pipelines.length > 0 ? (
          <table className="tl-table" style={{ marginBottom: 14 }}>
            <thead>
              <tr>
                <th>Pipeline</th>
                <th>Etapy</th>
                <th>Akcja</th>
              </tr>
            </thead>
            <tbody>
              {props.pipelines.map((p) => (
                <tr key={p.pipeline_id}>
                  <td>
                    <strong>{p.name}</strong> <code>v{p.version_number}</code>
                  </td>
                  <td style={{ fontSize: 12 }}>
                    {p.stages.map((st) => `${st.name}${st.depends_on.length ? ` (po: ${st.depends_on.join(",")})` : ""}`).join(" → ")}
                  </td>
                  <td>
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
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        ) : null}

        {props.pipelineRuns.length > 0 ? (
          <>
            <h4 className="tl-section-kicker">Wykonania pipeline’ów ({props.pipelineRuns.length})</h4>
            <table className="tl-table">
              <thead>
                <tr>
                  <th>ID</th>
                  <th>Pipeline</th>
                  <th>Status / Werdykt</th>
                  <th>Etapy</th>
                </tr>
              </thead>
              <tbody>
                {props.pipelineRuns.map((pr) => (
                  <tr key={pr.pipeline_run_id}>
                    <td><code>{pr.pipeline_run_id}</code></td>
                    <td><code>{pr.pipeline_id}@v{pr.pipeline_version}</code></td>
                    <td>
                      <span className={`tl-pill ${pr.verdict === "passed" ? "tl-pill--ok" : pr.verdict === "failed" ? "tl-pill--danger" : "tl-pill--warn"}`}>
                        {pr.verdict ?? pr.status}
                      </span>
                    </td>
                    <td>
                      <div style={{ display: "flex", flexWrap: "wrap", gap: 6 }}>
                        {pr.stages.map((st) => (
                          <span
                            key={st.stage_id}
                            className={`tl-pill ${st.status === "passed" ? "tl-pill--ok" : st.status === "failed" || st.status === "blocked" ? "tl-pill--danger" : "tl-pill--warn"}`}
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
          </>
        ) : null}
      </div>
    </div>
  );
}

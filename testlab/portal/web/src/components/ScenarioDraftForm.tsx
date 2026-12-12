import {
  Cpu,
  MonitorPlay,
  Plus,
  Save,
  Sparkles,
  Trash2,
} from "lucide-react";
import type { FormEvent } from "react";

import type {
  AssertionKind,
  EnvironmentRecord,
  ScenarioMode,
  UiScope,
  ValidationIssue,
} from "@testlab/contracts";
import {
  allowedAssertionKindsForMode,
  createDefaultAssertionRow,
  createNeutralDraftState,
  removeDraftStep,
  updateDraftStep,
  type DraftAssertionFormRow,
  type DraftFormState,
} from "../model/draftFormModel";

export interface ScenarioDraftFormProps {
  readonly state: DraftFormState;
  readonly editingScenarioId: string | null;
  readonly environments: readonly EnvironmentRecord[];
  readonly saving: boolean;
  readonly errorMessage: string | null;
  readonly validationIssues: readonly ValidationIssue[];
  readonly onChange: (next: DraftFormState) => void;
  readonly onSubmit: () => void;
  readonly onCancel: () => void;
}

const ASSERTION_LABELS: Record<AssertionKind, string> = {
  "ui.visible": "ui.visible — widoczność elementu",
  "ui.text": "ui.text — tekst elementu",
  "ui.value": "ui.value — wartość pola",
  "solver.completed": "solver.completed — potwierdzenie wykonania solvera",
  "numeric.close": "numeric.close — porównanie liczbowe ze wzorcem",
  "parity.close": "parity.close — parytet względem solvera referencyjnego / MuMax3",
  "series.close": "series.close — zgodność trajektorii czasowej",
  "field3d.close": "field3d.close — porównanie przestrzenne pól 3D (OVF 2.0 ↔ Zarr)",
  "convergence.order": "convergence.order — obserwowany rząd zbieżności",
  "spectrum.peaks": "spectrum.peaks — położenie i szerokość pików widmowych FMR",
  "hysteresis.metrics": "hysteresis.metrics — koercja i remanencja pętli histerezy",
  "stochastic.ensemble": "stochastic.ensemble — zgodność statystyczna zespołu termicznego",
  "perf.regression": "perf.regression — budżet wydajności kroku i pamięci VRAM",
};

export function ScenarioDraftForm(props: ScenarioDraftFormProps) {
  const { state } = props;
  const allowedKinds = allowedAssertionKindsForMode(state.mode, state.ui_scope);

  const handleModeChange = (nextMode: ScenarioMode) => {
    // Clicking the already-active mode tile must not wipe typed draft fields.
    if (props.editingScenarioId || nextMode === state.mode) return;
    const preset = createNeutralDraftState(
      nextMode,
      nextMode === "ui" ? state.ui_scope : "interface_only",
    );
    props.onChange({
      ...preset,
      author: state.author || "operator",
    });
  };

  const handleUiScopeChange = (nextScope: UiScope) => {
    const nextAssertions = [...state.assertions];
    if (nextScope === "interface_and_solver") {
      if (!nextAssertions.some((a) => a.kind === "solver.completed")) {
        nextAssertions.push(
          createDefaultAssertionRow(
            "solver.completed",
            nextAssertions.length + 1,
            state.steps[0]?.step_id ?? "s1",
          ),
        );
      }
    } else {
      const filtered = nextAssertions.filter(
        (a) => a.kind === "ui.visible" || a.kind === "ui.text" || a.kind === "ui.value",
      );
      if (filtered.length === 0) {
        filtered.push(
          createDefaultAssertionRow("ui.visible", 1, state.steps[0]?.step_id ?? "s1"),
        );
      }
      props.onChange({
        ...state,
        ui_scope: nextScope,
        assertions: filtered,
      });
      return;
    }

    props.onChange({
      ...state,
      ui_scope: nextScope,
      assertions: nextAssertions,
    });
  };

  const handleStepChange = (index: number, patch: { step_id?: string; action?: string }) => {
    props.onChange(updateDraftStep(state, index, patch));
  };

  const addStep = () => {
    const nextIdx = state.steps.length + 1;
    props.onChange({
      ...state,
      steps: [...state.steps, { step_id: `s${nextIdx}`, action: "" }],
    });
  };

  const removeStep = (index: number) => {
    if (state.steps.length <= 1) return;
    props.onChange(removeDraftStep(state, index));
  };

  const updateAssertion = (index: number, patch: Partial<DraftAssertionFormRow>) => {
    const next = state.assertions.map((row, i) => (i === index ? { ...row, ...patch } : row));
    props.onChange({ ...state, assertions: next });
  };

  const addAssertion = () => {
    const defaultKind: AssertionKind =
      state.mode === "solver_headless" ? "numeric.close" : "ui.visible";
    const nextIdx = state.assertions.length + 1;
    props.onChange({
      ...state,
      assertions: [
        ...state.assertions,
        createDefaultAssertionRow(defaultKind, nextIdx, state.steps[0]?.step_id ?? "s1"),
      ],
    });
  };

  const removeAssertion = (index: number) => {
    if (state.assertions.length <= 1) return;
    props.onChange({
      ...state,
      assertions: state.assertions.filter((_, i) => i !== index),
    });
  };

  const handleSubmit = (event: FormEvent) => {
    event.preventDefault();
    props.onSubmit();
  };

  const matchingEnvs = props.environments.filter((env) =>
    env.supported_modes.includes(state.mode),
  );

  return (
    <form onSubmit={handleSubmit} data-testid="scenario-draft-form">
      <div className="tl-surface-card">
        <div className="tl-surface-card__header">
          <div>
            <h2 className="tl-surface-card__title">
              {props.editingScenarioId
                ? `Nowa wersja scenariusza: ${props.editingScenarioId}`
                : "Nowy szkic scenariusza (testlab/v1)"}
            </h2>
            <p className="tl-surface-card__subtitle">
              Zapis tworzy niezmienną wersję w SQLite oraz kanoniczny manifest{" "}
              <code>scenario.yaml</code> gotowy do dalszej pracy w Codexie lub Gemini.
            </p>
          </div>

          {!props.editingScenarioId ? (
            <button
              type="button"
              className="fm-button fm-button--secondary"
              style={{ paddingInline: 10 }}
              onClick={() =>
                props.onChange(
                  createNeutralDraftState(
                    state.mode,
                    state.mode === "ui" ? state.ui_scope : "interface_only",
                  ),
                )
              }
            >
              <Sparkles size={13} aria-hidden="true" />
              <span>Neutralny szablon</span>
            </button>
          ) : null}
        </div>

        {/* Equal primary mode tiles */}
        <div className="tl-mode-grid" role="group" aria-label="Tryb wykonania scenariusza">
          <button
            type="button"
            className="tl-mode-tile"
            data-tone="physics"
            aria-pressed={state.mode === "solver_headless"}
            disabled={Boolean(props.editingScenarioId && state.mode !== "solver_headless")}
            data-testid="draft-mode-solver_headless"
            onClick={() => handleModeChange("solver_headless")}
          >
            <span className="tl-mode-tile__icon" aria-hidden="true">
              <Cpu size={18} />
            </span>
            <span>
              <span className="tl-mode-tile__title">Solvery bez UI</span>
              <span className="tl-mode-tile__desc">
                Tryb <code>solver_headless</code> · <code>scenario.py</code> · brak <code>ui_scope</code>
              </span>
            </span>
          </button>

          <button
            type="button"
            className="tl-mode-tile"
            data-tone="ui"
            aria-pressed={state.mode === "ui"}
            disabled={Boolean(props.editingScenarioId && state.mode !== "ui")}
            data-testid="draft-mode-ui"
            onClick={() => handleModeChange("ui")}
          >
            <span className="tl-mode-tile__icon" aria-hidden="true">
              <MonitorPlay size={18} />
            </span>
            <span>
              <span className="tl-mode-tile__title">UI i solvery przez UI</span>
              <span className="tl-mode-tile__desc">
                Tryb <code>ui</code> · <code>scenario.spec.ts</code> · Playwright Chromium
              </span>
            </span>
          </button>
        </div>

        {props.errorMessage ? (
          <div className="tl-alert" role="alert" style={{ marginBottom: 12 }}>
            <strong>{props.errorMessage}</strong>
            {props.validationIssues.length > 0 ? (
              <ul style={{ margin: "6px 0 0", paddingLeft: 18 }}>
                {props.validationIssues.map((issue, idx) => (
                  <li key={`${issue.field}-${idx}`}>
                    <code>{issue.field}</code>: {issue.message}
                  </li>
                ))}
              </ul>
            ) : null}
          </div>
        ) : null}

        <div className="tl-form-grid">
          <div className="tl-field">
            <label className="tl-label" htmlFor="tl-draft-id">
              Identyfikator katalogu (scenario_id)
            </label>
            <input
              id="tl-draft-id"
              className="tl-input tl-input--mono"
              data-testid="draft-scenario-id"
              value={state.scenario_id}
              disabled={Boolean(props.editingScenarioId)}
              onChange={(e) => props.onChange({ ...state, scenario_id: e.target.value })}
              placeholder="np. solver-smoke-01"
              required
            />
          </div>

          <div className="tl-field">
            <label className="tl-label" htmlFor="tl-draft-title">
              Tytuł scenariusza
            </label>
            <input
              id="tl-draft-title"
              className="tl-input"
              data-testid="draft-title"
              value={state.title}
              onChange={(e) => props.onChange({ ...state, title: e.target.value })}
              placeholder="Krótki opis techniczny scenariusza"
              required
            />
          </div>

          <div className="tl-field">
            <label className="tl-label" htmlFor="tl-draft-author">
              Autor
            </label>
            <input
              id="tl-draft-author"
              className="tl-input"
              value={state.author}
              onChange={(e) => props.onChange({ ...state, author: e.target.value })}
              placeholder="operator"
            />
          </div>

          {state.mode === "ui" ? (
            <div className="tl-field">
              <label className="tl-label" htmlFor="tl-draft-ui-scope">
                Zakres UI (ui_scope)
              </label>
              <select
                id="tl-draft-ui-scope"
                className="tl-select"
                data-testid="draft-ui-scope"
                value={state.ui_scope}
                onChange={(e) => handleUiScopeChange(e.target.value as UiScope)}
              >
                <option value="interface_only">interface_only — tylko interfejs</option>
                <option value="interface_and_solver">
                  interface_and_solver — interfejs + obliczenie solvera
                </option>
              </select>
            </div>
          ) : (
            <div className="tl-field">
              <label className="tl-label" htmlFor="tl-draft-ui-scope-disabled">
                Zakres UI (ui_scope)
              </label>
              <input
                id="tl-draft-ui-scope-disabled"
                className="tl-input tl-input--mono"
                value="(pominięte dla solver_headless)"
                disabled
              />
            </div>
          )}

          <div className="tl-field">
            <label className="tl-label" htmlFor="tl-draft-target">
              Logiczny cel (target)
            </label>
            <input
              id="tl-draft-target"
              className="tl-input tl-input--mono"
              list="tl-target-options"
              value={state.target}
              onChange={(e) => props.onChange({ ...state, target: e.target.value })}
              required
            />
            <datalist id="tl-target-options">
              {matchingEnvs.map((env) => (
                <option key={env.environment_id} value={env.target_key} />
              ))}
            </datalist>
          </div>

          <div className="tl-field">
            <label className="tl-label" htmlFor="tl-draft-profile">
              Profil wykonania (profile)
            </label>
            <input
              id="tl-draft-profile"
              className="tl-input tl-input--mono"
              list="tl-profile-options"
              value={state.profile}
              onChange={(e) => props.onChange({ ...state, profile: e.target.value })}
              required
            />
            <datalist id="tl-profile-options">
              {matchingEnvs.map((env) => (
                <option key={env.environment_id} value={env.default_profile} />
              ))}
            </datalist>
          </div>

          <div className="tl-field">
            <label className="tl-label" htmlFor="tl-draft-timeout">
              Limit czasu (timeout_s)
            </label>
            <input
              id="tl-draft-timeout"
              type="number"
              min={1}
              max={86400}
              className="tl-input tl-input--mono"
              value={state.timeout_s}
              onChange={(e) => props.onChange({ ...state, timeout_s: e.target.value })}
              required
            />
          </div>

          <div className="tl-field tl-field--full">
            <label className="tl-label" htmlFor="tl-draft-goal">
              Cel scenariusza
            </label>
            <textarea
              id="tl-draft-goal"
              className="tl-textarea"
              data-testid="draft-goal"
              value={state.goal}
              onChange={(e) => props.onChange({ ...state, goal: e.target.value })}
              placeholder="Opisz cel testu, badane zachowanie i kryterium odbioru…"
              required
            />
          </div>
          {state.inputs.length > 0 ? (
            <div className="tl-field tl-field--full" data-testid="draft-preserved-inputs">
              <span className="tl-label">Przypięte wejścia bazowe ({state.inputs.length})</span>
              <div style={{ display: "flex", flexWrap: "wrap", gap: 6 }}>
                {state.inputs.map((inp, idx) => (
                  <span key={`${inp.path}-${idx}`} className="tl-pill tl-pill--mono">
                    {inp.path} · {inp.sha256.slice(0, 12)}
                  </span>
                ))}
              </div>
            </div>
          ) : null}
        </div>
      </div>

      {/* Steps Editor */}
      <div className="tl-surface-card">
        <div className="tl-surface-card__header" style={{ marginBottom: 10 }}>
          <div>
            <h3 style={{ margin: 0, fontSize: 14, fontWeight: 600 }}>Kroki (steps)</h3>
            <p className="tl-surface-card__subtitle">
              Każdy krok ma trwały identyfikator <code>step_id</code> używany w asercjach oraz w{" "}
              <code>test.step()</code> / skrypcie.
            </p>
          </div>
          <button
            type="button"
            className="fm-button fm-button--secondary"
            style={{ paddingInline: 10 }}
            onClick={addStep}
          >
            <Plus size={13} aria-hidden="true" />
            <span>Dodaj krok</span>
          </button>
        </div>

        <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
          {state.steps.map((step, index) => (
            <div key={index} className="tl-sublist-row">
              <input
                className="tl-input tl-input--mono"
                aria-label={`Identyfikator kroku ${index + 1}`}
                value={step.step_id}
                onChange={(e) => handleStepChange(index, { step_id: e.target.value })}
                placeholder="s1"
                required
              />
              <input
                className="tl-input"
                aria-label={`Opis kroku ${index + 1}`}
                data-testid={`draft-step-action-${index}`}
                value={step.action}
                onChange={(e) => handleStepChange(index, { action: e.target.value })}
                placeholder="Opisz działanie operatora lub skryptu solvera…"
                required
              />
              <button
                type="button"
                className="fm-button fm-button--ghost"
                style={{ minWidth: 30, paddingInline: 6 }}
                disabled={state.steps.length <= 1}
                aria-label={`Usuń krok ${step.step_id}`}
                onClick={() => removeStep(index)}
              >
                <Trash2 size={14} aria-hidden="true" />
              </button>
            </div>
          ))}
        </div>
      </div>

      {/* Assertions / Expected Results Editor */}
      <div className="tl-surface-card">
        <div className="tl-surface-card__header" style={{ marginBottom: 10 }}>
          <div>
            <h3 style={{ margin: 0, fontSize: 14, fontWeight: 600 }}>
              Oczekiwane wyniki / Asercje (assertions)
            </h3>
            <p className="tl-surface-card__subtitle">
              {state.mode === "solver_headless"
                ? "Tryb solver_headless wymaga solver.completed oraz co najmniej jednej asercji numeric.close."
                : state.ui_scope === "interface_and_solver"
                  ? "Zakres interface_and_solver wymaga asercji UI oraz solver.completed."
                  : "Zakres interface_only wymaga co najmniej jednej asercji UI (ui.visible, ui.text lub ui.value)."}
            </p>
          </div>
          <button
            type="button"
            className="fm-button fm-button--secondary"
            style={{ paddingInline: 10 }}
            onClick={addAssertion}
          >
            <Plus size={13} aria-hidden="true" />
            <span>Dodaj asercję</span>
          </button>
        </div>

        <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
          {state.assertions.map((row, index) => (
            <div key={index} className="tl-assertion-row">
              <div className="tl-assertion-head">
                <input
                  className="tl-input tl-input--mono"
                  aria-label={`ID asercji ${index + 1}`}
                  value={row.assertion_id}
                  onChange={(e) => updateAssertion(index, { assertion_id: e.target.value })}
                  placeholder="a1"
                  required
                />
                <select
                  className="tl-select tl-input--mono"
                  aria-label={`Krok dla asercji ${index + 1}`}
                  value={row.step_id}
                  onChange={(e) => updateAssertion(index, { step_id: e.target.value })}
                >
                  {state.steps.map((s, stepIdx) => (
                    <option key={`${stepIdx}-${s.step_id}`} value={s.step_id}>
                      {s.step_id}
                    </option>
                  ))}
                </select>
                <select
                  className="tl-select"
                  aria-label={`Typ asercji ${index + 1}`}
                  value={row.kind}
                  onChange={(e) =>
                    updateAssertion(index, { kind: e.target.value as AssertionKind })
                  }
                >
                  {allowedKinds.map((kind) => (
                    <option key={kind} value={kind}>
                      {ASSERTION_LABELS[kind]}
                    </option>
                  ))}
                </select>
                <button
                  type="button"
                  className="fm-button fm-button--ghost"
                  style={{ minWidth: 30, paddingInline: 6 }}
                  disabled={state.assertions.length <= 1}
                  aria-label={`Usuń asercję ${row.assertion_id}`}
                  onClick={() => removeAssertion(index)}
                >
                  <Trash2 size={14} aria-hidden="true" />
                </button>
              </div>

              {row.kind === "ui.visible" || row.kind === "ui.text" || row.kind === "ui.value" ? (
                <div className="tl-form-grid">
                  <div className="tl-field">
                    <label className="tl-label">Typ lokalizatora</label>
                    <select
                      className="tl-select"
                      value={row.locatorType}
                      onChange={(e) =>
                        updateAssertion(index, {
                          locatorType: e.target.value as "test_id" | "role",
                        })
                      }
                    >
                      <option value="test_id">test_id</option>
                      <option value="role">role (+ opcjonalna nazwa)</option>
                    </select>
                  </div>
                  <div className="tl-field">
                    <label className="tl-label">
                      {row.locatorType === "test_id" ? "test_id" : "role"}
                    </label>
                    <input
                      className="tl-input tl-input--mono"
                      value={row.locatorValue}
                      onChange={(e) => updateAssertion(index, { locatorValue: e.target.value })}
                      placeholder={row.locatorType === "test_id" ? "observed-result" : "status"}
                      required
                    />
                  </div>
                  {row.locatorType === "role" ? (
                    <div className="tl-field">
                      <label className="tl-label">Dostępna nazwa (name)</label>
                      <input
                        className="tl-input"
                        value={row.locatorName}
                        onChange={(e) => updateAssertion(index, { locatorName: e.target.value })}
                      />
                    </div>
                  ) : null}
                  <div className="tl-field">
                    <label className="tl-label">Oczekiwana wartość (expected)</label>
                    {row.kind === "ui.visible" ? (
                      <select
                        className="tl-select"
                        value={row.expectedBool ? "true" : "false"}
                        onChange={(e) =>
                          updateAssertion(index, { expectedBool: e.target.value === "true" })
                        }
                      >
                        <option value="true">true (widoczny)</option>
                        <option value="false">false (ukryty)</option>
                      </select>
                    ) : row.kind === "ui.value" ? (
                      <div style={{ display: "flex", gap: 6 }}>
                        <select
                          className="tl-select"
                          style={{ width: 96, flex: "0 0 96px" }}
                          aria-label={`Typ oczekiwanej wartości asercji ${index + 1}`}
                          value={row.expectedValueType}
                          onChange={(e) =>
                            updateAssertion(index, {
                              expectedValueType: e.target.value as "string" | "number",
                            })
                          }
                        >
                          <option value="string">tekst</option>
                          <option value="number">liczba</option>
                        </select>
                        <input
                          className="tl-input"
                          type={row.expectedValueType === "number" ? "number" : "text"}
                          step="any"
                          value={row.expectedText}
                          onChange={(e) => updateAssertion(index, { expectedText: e.target.value })}
                          required
                        />
                      </div>
                    ) : (
                      <input
                        className="tl-input"
                        value={row.expectedText}
                        onChange={(e) => updateAssertion(index, { expectedText: e.target.value })}
                        required
                      />
                    )}
                  </div>
                </div>
              ) : row.kind === "solver.completed" ? (
                <div className="tl-form-grid">
                  <div className="tl-field">
                    <label className="tl-label">Oczekiwany profil (opcjonalnie)</label>
                    <input
                      className="tl-input tl-input--mono"
                      value={row.expectedProfile}
                      onChange={(e) => updateAssertion(index, { expectedProfile: e.target.value })}
                    />
                  </div>
                </div>
              ) : (
                <div className="tl-form-grid">
                  <div className="tl-field">
                    <label className="tl-label">Artefakt wyniku (actual.artifact)</label>
                    <input
                      className="tl-input tl-input--mono"
                      value={row.actualArtifact}
                      onChange={(e) => updateAssertion(index, { actualArtifact: e.target.value })}
                      required
                    />
                  </div>
                  <div className="tl-field">
                    <label className="tl-label">Pole wyniku (actual.field)</label>
                    <input
                      className="tl-input tl-input--mono"
                      value={row.actualField}
                      onChange={(e) => updateAssertion(index, { actualField: e.target.value })}
                      required
                    />
                  </div>
                  <div className="tl-field">
                    <label className="tl-label">Pole wzorca (reference.field)</label>
                    <input
                      className="tl-input tl-input--mono"
                      value={row.referenceField}
                      onChange={(e) => updateAssertion(index, { referenceField: e.target.value })}
                      required
                    />
                  </div>
                  <div className="tl-field">
                    <label className="tl-label">Źródło wzorca (reference.source)</label>
                    <input
                      className="tl-input"
                      value={row.referenceSource}
                      onChange={(e) => updateAssertion(index, { referenceSource: e.target.value })}
                    />
                  </div>
                  <div className="tl-field">
                    <label className="tl-label">Jednostka (unit)</label>
                    <input
                      className="tl-input tl-input--mono"
                      value={row.unit}
                      onChange={(e) => updateAssertion(index, { unit: e.target.value })}
                      required
                    />
                  </div>
                  <div className="tl-field">
                    <label className="tl-label">atol (&ge; 0)</label>
                    <input
                      className="tl-input tl-input--mono"
                      value={row.atol}
                      onChange={(e) => updateAssertion(index, { atol: e.target.value })}
                      required
                    />
                  </div>
                  <div className="tl-field">
                    <label className="tl-label">rtol (&ge; 0)</label>
                    <input
                      className="tl-input tl-input--mono"
                      value={row.rtol}
                      onChange={(e) => updateAssertion(index, { rtol: e.target.value })}
                      required
                    />
                  </div>
                </div>
              )}
            </div>
          ))}
        </div>
      </div>

      <div style={{ display: "flex", justifyContent: "flex-end", gap: 8 }}>
        <button
          type="button"
          className="fm-button fm-button--secondary"
          style={{ paddingInline: 14 }}
          onClick={props.onCancel}
        >
          Anuluj
        </button>
        <button
          type="submit"
          className="fm-button fm-button--primary"
          style={{ paddingInline: 16 }}
          disabled={props.saving}
          data-testid="draft-save-button"
        >
          <Save size={14} aria-hidden="true" />
          <span>
            {props.saving
              ? "Zapisywanie…"
              : props.editingScenarioId
                ? "Zapisz nową wersję"
                : "Zapisz szkic (v1)"}
          </span>
        </button>
      </div>
    </form>
  );
}

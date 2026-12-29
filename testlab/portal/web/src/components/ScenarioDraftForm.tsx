import {
  Cpu,
  MonitorPlay,
  Plus,
  Save,
  Sparkles,
  Trash2,
} from "lucide-react";
import { useLayoutEffect, useRef, useState, type FormEvent } from "react";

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
  draftEntrypointSource,
  removeDraftStep,
  updateDraftStep,
  type DraftAssertionFormRow,
  type DraftFormState,
} from "../model/draftFormModel";
import { usePortalReadOnly } from "../hooks/usePortalReadOnly";
import { ConfirmDialog } from "./ConfirmDialog";
import { FullmagCodeEditor } from "./FullmagCodeEditor";
import { NumericDraftInput } from "./NumericDraftInput";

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
  "ui.visible": "Widoczność elementu · ui.visible",
  "ui.text": "Tekst elementu · ui.text",
  "ui.value": "Wartość pola · ui.value",
  "solver.completed": "Zakończenie obliczeń · solver.completed",
  "numeric.close": "Porównanie ze wzorcem · numeric.close",
  "parity.close": "Parytet wyników · parity.close",
  "series.close": "Zgodność trajektorii czasowej · series.close",
  "field3d.close": "Porównanie przestrzenne pól 3D (OVF 2.0 ↔ Zarr) · field3d.close",
  "convergence.order": "Obserwowany rząd zbieżności · convergence.order",
  "spectrum.peaks": "Położenie i szerokość pików widmowych FMR · spectrum.peaks",
  "hysteresis.metrics": "Koercja i remanencja pętli histerezy · hysteresis.metrics",
  "stochastic.ensemble": "Zgodność statystyczna zespołu termicznego · stochastic.ensemble",
  "perf.regression": "Budżet wydajności kroku i pamięci VRAM · perf.regression",
};

function nextFreeIndex(prefix: string, ids: string[]): number {
  const taken = new Set(ids.map(id => id.trim()));
  let index = 1;
  while (taken.has(prefix + index)) index++;
  return index;
}

export function ScenarioDraftForm(props: ScenarioDraftFormProps) {
  const readOnly = usePortalReadOnly();
  const { state } = props;
  const allowedKinds = allowedAssertionKindsForMode(state.mode, state.ui_scope);
  const isUi = state.mode === "ui";
  const entrypoint = isUi ? "scenario.spec.ts" : "scenario.py";
  const source = draftEntrypointSource(state);
  const sourceMissing = !source.trim();
  const files = Object.keys(state.packageFiles ?? {});
  const [confirmation, setConfirmation] = useState<{
    title: string; message: string; confirmLabel: string; next: DraftFormState;
    focusAfter?: string;
  } | null>(null);

  const pendingFocus = useRef<string | null>(null);
  useLayoutEffect(() => {
    if (!pendingFocus.current) return;
    document.getElementById(pendingFocus.current)?.focus();
    pendingFocus.current = null;
  }, [state.steps.length, state.assertions.length]);

  const applyPreset = (nextMode: ScenarioMode) => {
    if (props.editingScenarioId) return;
    const preset = createNeutralDraftState(nextMode, nextMode === "ui" ? state.ui_scope : "interface_only");
    const next = { ...preset, author: state.author || "operator" };
    const original = createNeutralDraftState(state.mode, state.ui_scope);
    if (JSON.stringify({ ...original, author: state.author }) === JSON.stringify(state)) {
      if (nextMode !== state.mode) props.onChange(next);
      return;
    }
    setConfirmation({
      title: nextMode === state.mode ? "Przywrócić szablon?" : "Zmienić tryb scenariusza?",
      message: "Szablon zastąpi bieżące pola, kroki, asercje i kod. Zachowasz nazwę autora.",
      confirmLabel: "Zastosuj szablon",
      next,
    });
  };

  const nextAssertionIndex = () => nextFreeIndex("a", state.assertions.map(row => row.assertion_id));

  const handleUiScopeChange = (nextScope: UiScope) => {
    const nextAssertions = [...state.assertions];
    if (nextScope === "interface_and_solver") {
      if (!nextAssertions.some((a) => a.kind === "solver.completed")) {
        nextAssertions.push(
          createDefaultAssertionRow(
            "solver.completed",
            nextAssertionIndex(),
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
      setConfirmation({
        title: "Ograniczyć zakres do interfejsu?",
        message: "Z formularza znikną asercje solvera. Sprawdź też wywołania w ręcznie edytowanym kodzie.",
        confirmLabel: "Zmień zakres",
        next: { ...state, ui_scope: nextScope, assertions: filtered },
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
    const nextIdx = nextFreeIndex("s", state.steps.map(step => step.step_id));
    pendingFocus.current = `tl-step-${state.steps.length}-action`;
    props.onChange({
      ...state,
      steps: [...state.steps, { step_id: `s${nextIdx}`, action: "" }],
    });
  };

  const removeStep = (index: number) => {
    if (state.steps.length <= 1) return;
    setConfirmation({
      title: "Usunąć krok?",
      message: "Powiązane asercje przejdą do pierwszego pozostałego kroku.",
      confirmLabel: "Usuń krok",
      next: removeDraftStep(state, index),
      focusAfter: `tl-step-${Math.min(index, state.steps.length - 2)}-action`,
    });
  };

  const updateAssertion = (index: number, patch: Partial<DraftAssertionFormRow>) => {
    const next = state.assertions.map((row, i) => (i === index ? { ...row, ...patch } : row));
    props.onChange({ ...state, assertions: next });
  };

  const addAssertion = () => {
    const defaultKind: AssertionKind =
      state.mode === "solver_headless" ? "numeric.close" : "ui.visible";
    const nextIdx = nextAssertionIndex();
    pendingFocus.current = `tl-draft-${state.assertions.length}-kind`;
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
    setConfirmation({
      title: "Usunąć asercję?",
      message: `Scenariusz przestanie sprawdzać warunek „${state.assertions[index]?.assertion_id}”.`,
      confirmLabel: "Usuń asercję",
      focusAfter: `tl-draft-${Math.min(index, state.assertions.length - 2)}-kind`,
      next: { ...state, assertions: state.assertions.filter((_, i) => i !== index) },
    });
  };

  const handleSubmit = (event: FormEvent) => {
    event.preventDefault();
    if (readOnly || props.saving || sourceMissing) return;
    props.onSubmit();
  };

  const matchingEnvs = props.environments.filter((env) =>
    env.supported_modes.includes(state.mode),
  );

  return (
    <form className="tl-draft-form" onSubmit={handleSubmit} data-testid="scenario-draft-form" aria-busy={props.saving}>
      <ConfirmDialog
        open={confirmation !== null}
        title={confirmation?.title ?? ""}
        message={confirmation?.message ?? ""}
        confirmLabel={confirmation?.confirmLabel}
        destructive
        onCancel={() => setConfirmation(null)}
        onConfirm={() => {
          if (confirmation) {
            pendingFocus.current = confirmation.focusAfter ?? null;
            props.onChange(confirmation.next);
          }
          setConfirmation(null);
        }}
      />
      <div className="tl-surface-card" inert={props.saving}>
        <div className="tl-surface-card__header">
          <div>
            <h2 className="tl-surface-card__title">
              {props.editingScenarioId
                ? `Nowa wersja · ${props.editingScenarioId}`
                : "Nowy szkic scenariusza"}
            </h2>
            <p className="tl-surface-card__subtitle">
              {props.editingScenarioId
                ? "Zapis utworzy osobną wersję. Poprzedni kod i wyniki pozostaną dostępne."
                : "Określ cel testu, opisz kroki i sprawdź kod przed zapisem."}
            </p>
          </div>

          {!props.editingScenarioId ? (
            <button
              type="button"
              className="fm-button fm-button--secondary"
              style={{ paddingInline: 10 }}
              onClick={() => applyPreset(state.mode)}
            >
              <Sparkles size={13} aria-hidden="true" />
              <span>Przywróć szablon</span>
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
            onClick={() => { if (isUi) applyPreset("solver_headless"); }}
          >
            <span className="tl-mode-tile__icon" aria-hidden="true">
              <Cpu size={18} />
            </span>
            <span>
              <span className="tl-mode-tile__title">Solver bez interfejsu</span>
              <span className="tl-mode-tile__desc">
                Python · <code>scenario.py</code>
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
            onClick={() => { if (!isUi) applyPreset("ui"); }}
          >
            <span className="tl-mode-tile__icon" aria-hidden="true">
              <MonitorPlay size={18} />
            </span>
            <span>
              <span className="tl-mode-tile__title">Interfejs w przeglądarce</span>
              <span className="tl-mode-tile__desc">
                Playwright · <code>scenario.spec.ts</code>
              </span>
            </span>
          </button>
        </div>

        <div className="tl-form-grid">
          <div className="tl-field">
            <label className="tl-label" htmlFor="tl-draft-id">
              ID scenariusza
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
                Zakres testu
              </label>
              <select
                id="tl-draft-ui-scope"
                className="tl-select"
                data-testid="draft-ui-scope"
                value={state.ui_scope}
                onChange={(e) => handleUiScopeChange(e.target.value as UiScope)}
              >
                <option value="interface_only">Tylko interfejs</option>
                <option value="interface_and_solver">
                  Interfejs i obliczenia solvera
                </option>
              </select>
            </div>
          ) : null}

          <div className="tl-field">
            <label className="tl-label" htmlFor="tl-draft-target">
              Aplikacja docelowa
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
              Limit czasu (s)
            </label>
            <NumericDraftInput
              id="tl-draft-timeout"
              className="tl-input tl-input--mono"
              value={Number.isFinite(Number(state.timeout_s)) && state.timeout_s.trim() ? Number(state.timeout_s) : 3600}
              min={1}
              max={259200}
              integer
              onCommit={(next) => props.onChange({ ...state, timeout_s: String(next) })}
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
      <div className="tl-surface-card" inert={props.saving}>
        <div className="tl-surface-card__header" style={{ marginBottom: 10 }}>
          <div>
            <h3 style={{ margin: 0, fontSize: 14, fontWeight: 600 }}>Kroki testu</h3>
            <p className="tl-surface-card__subtitle">
              Identyfikator łączy krok z asercjami. Opis pomaga zrozumieć działanie skryptu.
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
              <div className="tl-field">
                <label className="tl-label" htmlFor={`tl-step-${index}-id`}>ID kroku</label>
                <input
                  id={`tl-step-${index}-id`}
                  className="tl-input tl-input--mono"
                  aria-label={`ID kroku ${index + 1}`}
                  value={step.step_id}
                  onChange={(e) => handleStepChange(index, { step_id: e.target.value })}
                  placeholder="s1"
                  required
                />
              </div>
              <div className="tl-field">
                <label className="tl-label" htmlFor={`tl-step-${index}-action`}>Opis kroku</label>
                <input
                  id={`tl-step-${index}-action`}
                  className="tl-input"
                  aria-label={`Opis kroku ${index + 1}`}
                  data-testid={`draft-step-action-${index}`}
                  value={step.action}
                  onChange={(e) => handleStepChange(index, { action: e.target.value })}
                  placeholder="Opisz działanie operatora lub skryptu solvera…"
                  required
                />
              </div>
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
      <div className="tl-surface-card" inert={props.saving}>
        <div className="tl-surface-card__header" style={{ marginBottom: 10 }}>
          <div>
            <h3 style={{ margin: 0, fontSize: 14, fontWeight: 600 }}>
              Asercje
            </h3>
            <p className="tl-surface-card__subtitle">
              {state.mode === "solver_headless"
                ? "Sprawdź zakończenie obliczeń i porównaj co najmniej jeden wynik ze wzorcem."
                : state.ui_scope === "interface_and_solver"
                  ? "Sprawdź interfejs i zakończenie obliczeń."
                  : "Sprawdź widoczność, tekst lub wartość co najmniej jednego elementu."}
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
            <div key={index} className="tl-assertion-row" role="group" aria-label={`Asercja ${index + 1}`}>
              <div className="tl-assertion-head">
                <div className="tl-field">
                  <label className="tl-label" htmlFor={`tl-draft-${index}-id`}>ID asercji</label>
                  <input
                    id={`tl-draft-${index}-id`}
                    className="tl-input tl-input--mono"
                    aria-label={`ID asercji ${index + 1}`}
                    value={row.assertion_id}
                    onChange={(e) => updateAssertion(index, { assertion_id: e.target.value })}
                    placeholder="a1"
                    required
                  />
                </div>
                <div className="tl-field">
                  <label className="tl-label" htmlFor={`tl-draft-${index}-step`}>Krok</label>
                  <select
                    id={`tl-draft-${index}-step`}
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
                </div>
                <div className="tl-field">
                  <label className="tl-label" htmlFor={`tl-draft-${index}-kind`}>Typ asercji</label>
                  <select
                    id={`tl-draft-${index}-kind`}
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
                </div>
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
                    <label className="tl-label" htmlFor={`tl-draft-${index}-locatorType`}>Typ lokalizatora</label>
                    <select
                      className="tl-select"
                      id={`tl-draft-${index}-locatorType`}
                      value={row.locatorType}
                      onChange={(e) =>
                        updateAssertion(index, {
                          locatorType: e.target.value as "test_id" | "role",
                        })
                      }
                    >
                      <option value="test_id">ID testowe</option>
                      <option value="role">Rola i nazwa</option>
                    </select>
                  </div>
                  <div className="tl-field">
                    <label className="tl-label" htmlFor={`tl-draft-${index}-locatorValue`}>
                      {row.locatorType === "test_id" ? "ID testowe" : "Rola elementu"}
                    </label>
                    <input
                      className="tl-input tl-input--mono"
                      id={`tl-draft-${index}-locatorValue`}
                      value={row.locatorValue}
                      onChange={(e) => updateAssertion(index, { locatorValue: e.target.value })}
                      placeholder={row.locatorType === "test_id" ? "observed-result" : "status"}
                      required
                    />
                  </div>
                  {row.locatorType === "role" ? (
                    <div className="tl-field">
                      <label className="tl-label" htmlFor={`tl-draft-${index}-locatorName`}>Nazwa dostępności</label>
                      <input
                        className="tl-input"
                        id={`tl-draft-${index}-locatorName`}
                        value={row.locatorName}
                        onChange={(e) => updateAssertion(index, { locatorName: e.target.value })}
                      />
                    </div>
                  ) : null}
                  <div className="tl-field">
                    <label className="tl-label" htmlFor={`tl-draft-${index}-expected`}>Oczekiwana wartość</label>
                    {row.kind === "ui.visible" ? (
                      <select
                        className="tl-select"
                        id={`tl-draft-${index}-expected`}
                        value={row.expectedBool ? "true" : "false"}
                        onChange={(e) =>
                          updateAssertion(index, { expectedBool: e.target.value === "true" })
                        }
                      >
                        <option value="true">Widoczny</option>
                        <option value="false">Ukryty</option>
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
                          id={`tl-draft-${index}-expected`}
                          value={row.expectedText}
                          onChange={(e) => updateAssertion(index, { expectedText: e.target.value })}
                          required
                        />
                      </div>
                    ) : (
                      <input
                        className="tl-input"
                        id={`tl-draft-${index}-expected`}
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
                    <label className="tl-label" htmlFor={`tl-draft-${index}-expectedProfile`}>Oczekiwany profil (opcjonalnie)</label>
                    <input
                      className="tl-input tl-input--mono"
                      id={`tl-draft-${index}-expectedProfile`}
                      value={row.expectedProfile}
                      onChange={(e) => updateAssertion(index, { expectedProfile: e.target.value })}
                    />
                  </div>
                </div>
              ) : (
                <div className="tl-form-grid">
                  <div className="tl-field">
                    <label className="tl-label" htmlFor={`tl-draft-${index}-actualArtifact`}>Plik wyniku</label>
                    <input
                      className="tl-input tl-input--mono"
                      id={`tl-draft-${index}-actualArtifact`}
                      value={row.actualArtifact}
                      onChange={(e) => updateAssertion(index, { actualArtifact: e.target.value })}
                      required
                    />
                  </div>
                  <div className="tl-field">
                    <label className="tl-label" htmlFor={`tl-draft-${index}-actualField`}>Pole wyniku</label>
                    <input
                      className="tl-input tl-input--mono"
                      id={`tl-draft-${index}-actualField`}
                      value={row.actualField}
                      onChange={(e) => updateAssertion(index, { actualField: e.target.value })}
                      required
                    />
                  </div>
                  <div className="tl-field">
                    <label className="tl-label" htmlFor={`tl-draft-${index}-referenceField`}>Pole wzorca</label>
                    <input
                      className="tl-input tl-input--mono"
                      id={`tl-draft-${index}-referenceField`}
                      value={row.referenceField}
                      onChange={(e) => updateAssertion(index, { referenceField: e.target.value })}
                      required
                    />
                  </div>
                  <div className="tl-field">
                    <label className="tl-label" htmlFor={`tl-draft-${index}-referenceSource`}>Źródło wzorca</label>
                    <input
                      className="tl-input"
                      id={`tl-draft-${index}-referenceSource`}
                      value={row.referenceSource}
                      onChange={(e) => updateAssertion(index, { referenceSource: e.target.value })}
                    />
                  </div>
                  <div className="tl-field">
                    <label className="tl-label" htmlFor={`tl-draft-${index}-unit`}>Jednostka</label>
                    <input
                      className="tl-input tl-input--mono"
                      id={`tl-draft-${index}-unit`}
                      value={row.unit}
                      onChange={(e) => updateAssertion(index, { unit: e.target.value })}
                      required
                    />
                  </div>
                  <div className="tl-field">
                    <label className="tl-label" htmlFor={`tl-draft-${index}-atol`}>Tolerancja bezwzględna (atol)</label>
                    <input
                      className="tl-input tl-input--mono"
                      id={`tl-draft-${index}-atol`}
                      value={row.atol}
                      onChange={(e) => updateAssertion(index, { atol: e.target.value })}
                      required
                    />
                  </div>
                  <div className="tl-field">
                    <label className="tl-label" htmlFor={`tl-draft-${index}-rtol`}>Tolerancja względna (rtol)</label>
                    <input
                      className="tl-input tl-input--mono"
                      id={`tl-draft-${index}-rtol`}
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

      <section className="tl-surface-card" aria-labelledby="tl-draft-code-title" inert={props.saving}>
        <div className="tl-surface-card__header">
          <div>
            <h3 id="tl-draft-code-title" className="tl-surface-card__title">
              {isUi ? "Kod testu Playwright" : "Kod scenariusza"}
            </h3>
            <p className="tl-surface-card__subtitle">
              {isUi && state.entrypointSource === undefined
                ? "Szablon aktualizuje ID kroków i asercji. Po wpisaniu własnych akcji aktualizuj też identyfikatory w kodzie."
                : isUi
                  ? "Przy zmianie identyfikatorów zaktualizuj też wywołania test.step i lab.check."
                  : "Skrypt zapisuje wyniki w katalogu TESTLAB_OUTPUT_DIR."}
            </p>
          </div>
          {isUi && state.entrypointSource !== undefined && (
            <button type="button" className="fm-button fm-button--secondary"
              onClick={() => {
                const next = { ...state, entrypointSource: undefined };
                if (sourceMissing) props.onChange(next);
                else setConfirmation({
                  title: "Zastąpić kod szablonem?",
                  message: "Szablon wygeneruje kroki i asercje z formularza. Zastąpi wszystkie ręcznie napisane akcje.",
                  confirmLabel: "Zastąp kod",
                  next,
                });
              }}
            >
              {sourceMissing ? "Wygeneruj szablon" : "Przywróć kod z formularza"}
            </button>
          )}
        </div>
        <FullmagCodeEditor
          key={`${props.editingScenarioId ?? "new"}-${entrypoint}`}
          value={source}
          language={isUi ? "typescript" : "python"}
          ariaLabel={`Kod pliku ${entrypoint}`}
          fileLabel={entrypoint}
          readOnly={props.saving}
          minHeight={200}
          maxHeight={460}
          testId="draft-entrypoint-editor"
          onChange={entrypointSource => props.onChange({ ...state, entrypointSource })}
        />
        {sourceMissing && (
          <div className="tl-alert tl-alert--danger" role="alert" id="tl-draft-source-error">
            Uzupełnij kod w pliku <code>{entrypoint}</code>, aby zapisać wersję.
          </div>
        )}
        {files.length > 0 && (
          <details className="tl-draft-files" data-testid="draft-preserved-files">
            <summary>Dołączone pliki ({files.length})</summary>
            <ul>{files.map(path => <li key={path}><code>{path}</code></li>)}</ul>
          </details>
        )}
      </section>

      {props.errorMessage ? (
        <div className="tl-alert tl-alert--danger" role="alert">
          <strong>{props.errorMessage}</strong>
          {props.validationIssues.length > 0 ? (
            <ul style={{ margin: "6px 0 0", paddingLeft: 18 }}>
              {props.validationIssues.map((issue, idx) => (
                <li key={`${issue.field}-${idx}`}>
                  <code>{issue.field}</code> · {issue.message}
                </li>
              ))}
            </ul>
          ) : null}
        </div>
      ) : null}

      <div className="tl-draft-actions">
        <button
          type="button"
          className="fm-button fm-button--secondary"
          style={{ paddingInline: 14 }}
          disabled={props.saving}
          onClick={props.onCancel}
        >
          Anuluj
        </button>
        <button
          type="submit"
          className="fm-button fm-button--primary"
          style={{ paddingInline: 16 }}
          disabled={readOnly || props.saving || sourceMissing}
          aria-describedby={sourceMissing ? "tl-draft-source-error" : undefined}
          data-testid="draft-save-button"
        >
          <Save size={14} aria-hidden="true" />
          <span>
            {props.saving
              ? "Zapisywanie…"
              : props.editingScenarioId
                ? "Zapisz nową wersję"
                : "Zapisz szkic"}
          </span>
        </button>
      </div>
    </form>
  );
}

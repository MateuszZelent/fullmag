import {
  ArrowLeft, ArrowRight, Code2, FlaskConical, Play, RotateCcw, Save, Wand2,
} from "lucide-react";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import type {
  ComparisonCampaignRecord, EnvironmentRecord, Mx3TranslateResponse, ProvisionerCheckoutInfo, ScenarioDetailRecord,
  ScenarioDraftInput, StudySourceKind,
} from "@testlab/contracts";

import PRESET_CATALOG from "../../../../catalog/repo-suites.json?raw";
import ANISENERGY_MX3 from "../../../../adapters/fullmag-scenarios/anisenergy-parity-convergence/reference.mx3?raw";
import ANISENERGY_PY from "../../../../adapters/fullmag-scenarios/anisenergy-parity-convergence/scenario.py?raw";
import ANISENERGY_OBSERVABLES from "../../../../adapters/fullmag-scenarios/anisenergy-parity-convergence/observables.py?raw";
import REGIONAL_PY from "../../../../adapters/fullmag-scenarios/regional-exchange-spatial-convergence/scenario.py?raw";
import REGIONAL_OBSERVABLES from "../../../../adapters/fullmag-scenarios/regional-exchange-spatial-convergence/observables.py?raw";
import { testlabApi } from "../api/client";
import { buildTargetRevisionPayload, targetRevisionIssue, type TargetRevisionSelection } from "../model/v2Helpers";
import {
  appendWizardOraclePreset, buildAssertionsFromWizardCriteria, createDefaultStudyVariants, createMx3TranslationScope,
  getWizardSteps, mx3ExpectsToWizardCriteria, mx3ImportFailure, mx3ImportSummary, mx3ScriptConflict,
  readWizardPreset, replaceWizardMx3Criteria, resolveWizardSourceSwitch,
  wizardCriterionIssue, type WizardCriterionDraft,
} from "../model/v3Helpers";
import { campaignSettings, pythonWizardCriteria, reconcileWizardCriteria, studyId } from "../model/studyPlan";
import { formatPolishCount } from "../model/studyStudioModel";
import { ConfirmDialog } from "./ConfirmDialog";
import { NumericDraftInput } from "./NumericDraftInput";
import { OracleOptions, StudyPlanControls } from "./StudyPlanControls";
export { NumericDraftInput };
import { StudyPlanQueue } from "./StudyPlanQueue";
import { StudyPlanScripts } from "./StudyPlanScripts";
import { useStudySubmission, type StudyChangeEvents } from "./StudySubmission";
import { StudyWizardCriteria } from "./StudyWizardCriteria";
import { WizardSourceEditors, WizardTranslationEditors } from "./StudyWizardEditors";
import { usePortalReadOnly } from "../hooks/usePortalReadOnly";
import { planSettings, useStudyPlanner } from "./useStudyPlanner";

export interface StudyWizardProps extends StudyChangeEvents {
  readonly targetRevision: TargetRevisionSelection;
  readonly revisionControls: React.ReactNode;
  readonly checkouts: readonly ProvisionerCheckoutInfo[];
  readonly environments?: readonly EnvironmentRecord[];
  readonly onCancel: () => void;
  readonly onCreated: (scenario: ScenarioDetailRecord, campaign: ComparisonCampaignRecord | null, versionId: string) => void;
}

const STARTER_CLEAN_MX3 = `// Wklej swój skrypt MuMax3 (.mx3) — przykład minimalnej relaksacji:
SetGridsize(16, 16, 1)
SetCellsize(4e-9, 4e-9, 4e-9)

Msat = 800e3
Aex = 13e-12
alpha = 0.5
B_ext = vector(0.05, 0, 0)
m = uniform(0.8, 0.6, 0)

Relax()
Save(m)
`;

const ANISENERGY = readWizardPreset(PRESET_CATALOG, "anisenergy-parity-convergence");
const REGIONAL = readWizardPreset(PRESET_CATALOG, "regional-exchange-spatial-convergence");
type Preset = "clean" | "anisenergy" | "regional";
const stepLabels = { source: "Źródło", translate: "Translacja", variants: "Warianty", queue: "Kolejka i start" };

interface SourceDraft {
  readonly kind: StudySourceKind;
  readonly id: string;
  readonly title: string;
  readonly goal: string;
  readonly family: string;
  readonly mx3: string;
  readonly python: string | null;
  readonly observables: string;
  readonly mx3Rows: readonly WizardCriterionDraft[];
  readonly pythonRows: readonly WizardCriterionDraft[] | null;
  readonly fixedAssertions: typeof REGIONAL.fixedAssertions;
  readonly editedPython: boolean;
}

function sourceDraft(preset: Preset): SourceDraft {
  const clean: SourceDraft = {
    kind: "mx3", id: "", title: "", goal: "", family: "mumax_parity",
    mx3: STARTER_CLEAN_MX3, python: null, observables: "", editedPython: false,
    mx3Rows: appendWizardOraclePreset([], "m_average", STARTER_CLEAN_MX3), pythonRows: null,
    fixedAssertions: [],
  };
  if (preset === "anisenergy") return {
    ...clean, id: "mx3-anisenergy-study", family: "anisotropy_energy", mx3: ANISENERGY_MX3, mx3Rows: [],
    title: "Anisenergy — parytet MuMax3 vs Fullmag i zbieżność Δt",
    goal: "Weryfikacja zachowania energii anizotropii (α=1 → α=0) i parytetu MuMax3 względem FDM/FEM.",
  };
  if (preset === "regional") return {
    ...clean, kind: "fullmag_python", id: "regional-exchange-study", family: "exchange_convergence",
    title: "Niejednorodna fala wymienna — zbieżność przestrzenna FDM vs FEM",
    goal: "Porównanie rzędu zbieżności przestrzennej (nx = 8/16/32) względem rozwiązania analitycznego.",
    python: REGIONAL_PY, observables: REGIONAL_OBSERVABLES, pythonRows: REGIONAL.criteria, editedPython: true,
    fixedAssertions: REGIONAL.fixedAssertions,
  };
  return clean;
}

function presetSettings(preset: Preset) {
  if (preset === "anisenergy") return planSettings(ANISENERGY.variants, true, "dt_fs");
  if (preset === "regional") return planSettings(REGIONAL.variants, false, "nx_grid");
  return planSettings(createDefaultStudyVariants(), true);
}

function metadataIssue(draft: SourceDraft, id: string) {
  if (draft.title.trim().length === 1) return { field: "title", message: "Tytuł musi zawierać co najmniej dwa znaki." };
  if (!id) return { field: "id", message: "Podaj tytuł lub identyfikator badania." };
  if (!/^[a-z0-9][a-z0-9_-]{1,63}$/.test(id)) {
    return { field: "id", message: "Identyfikator musi zaczynać się od litery lub cyfry i zawierać od 2 do 64 znaków." };
  }
  if (draft.goal.trim() && draft.goal.trim().length < 3) return { field: "goal", message: "Cel musi zawierać co najmniej trzy znaki." };
  return null;
}

interface Confirmation {
  readonly title: string;
  readonly message: string;
  readonly confirmLabel: string;
  readonly apply: () => void;
}

export function StudyWizard(props: StudyWizardProps) {
  const readOnly = usePortalReadOnly();
  const [draft, setDraft] = useState(() => sourceDraft("clean"));
  const [template, setTemplate] = useState<Preset>("clean");
  const [initialPlan, setInitialPlan] = useState(() => presetSettings("clean"));
  const [edited, setEdited] = useState(false);
  const [generation, setGeneration] = useState(0);
  const [stepIndex, setStepIndex] = useState(0);
  const [confirmation, setConfirmation] = useState<Confirmation | null>(null);
  const [translated, setTranslated] = useState<{ source: string; result: Mx3TranslateResponse } | null>(null);
  const [translating, setTranslating] = useState(false);
  const [translationError, setTranslationError] = useState<string | null>(null);
  const [detached, setDetached] = useState(0);
  const [scope] = useState(createMx3TranslationScope);
  useEffect(() => () => scope.invalidate(), [scope]);

  const steps = getWizardSteps(draft.kind);
  const step = steps[stepIndex]!;
  const mx3 = draft.kind === "mx3";
  const python = draft.python ?? "";
  const translation = mx3 && translated?.source === draft.mx3 ? translated.result : null;
  const stale = mx3 && translated != null && !translation;
  const rows = mx3 ? draft.mx3Rows : draft.pythonRows ?? [];
  const planner = useStudyPlanner({
    initial: () => initialPlan, active: step.id === "variants" || step.id === "queue",
    studyPy: python, reference: mx3 ? draft.mx3 : null, requiresOracle: mx3 && rows.some(row => row.mode === "oracle_mumax3"),
  });
  const changed = edited || planner.settings !== initialPlan;
  const submission = useStudySubmission(props, changed || template !== "clean", (saved, campaign) => {
    if (saved) props.onCreated(saved.scenario, campaign, saved.version.version_id);
  });
  const busy = translating || submission.busy;
  const revision = buildTargetRevisionPayload(props.targetRevision, props.checkouts);
  const targetIssue = targetRevisionIssue(props.targetRevision, props.checkouts);
  const id = studyId(draft.id, draft.title);
  const identityIssue = metadataIssue(draft, id);
  const invalidRow = rows.findIndex(row => wizardCriterionIssue(row, draft.kind));
  const sourceIssue = identityIssue?.message ?? (!rows.length ? "Dodaj co najmniej jedno kryterium liczbowe."
    : invalidRow !== -1 ? `Kryterium ${invalidRow + 1} wymaga poprawy. ${wizardCriterionIssue(rows[invalidRow]!, draft.kind)}`
    : !python.trim() ? "Uzupełnij kod w pliku scenario.py." : null);

  const stepHeader = useRef<HTMLElement>(null);
  const panel = useRef<HTMLDivElement>(null);
  const restoreFocus = useRef(false);
  useLayoutEffect(() => {
    if (!restoreFocus.current) return;
    restoreFocus.current = false;
    panel.current?.focus({ preventScroll: true });
    stepHeader.current?.scrollIntoView({ block: "start" });
  }, [stepIndex, generation]);

  function showStep(index: number) {
    restoreFocus.current = index !== stepIndex;
    setStepIndex(index);
    submission.clearError();
  }
  function edit(patch: Partial<SourceDraft>) {
    setDraft(previous => ({ ...previous, ...patch }));
    setEdited(true);
    submission.clearError();
  }
  function changeKind(kind: StudySourceKind) {
    if (kind === draft.kind) return;
    const next = resolveWizardSourceSwitch({
      nextKind: kind, currentMx3Source: draft.mx3, currentStudyPy: python,
      defaultMx3Starter: STARTER_CLEAN_MX3, defaultPythonStarter: ANISENERGY_PY,
    });
    // The two paths keep separate assertions. A Python-only package cannot depend on an absent .mx3 file.
    const pythonRows = kind === "fullmag_python" && !draft.pythonRows
      ? pythonWizardCriteria(next.preservedExistingPython ? draft.mx3Rows : ANISENERGY.criteria)
      : draft.pythonRows;
    // The default Python study is judged by quantities that its own observables.py computes.
    const observables = kind === "fullmag_python" && !draft.pythonRows && !next.preservedExistingPython
      ? ANISENERGY_OBSERVABLES : draft.observables;
    setDraft({ ...draft, kind, python: draft.python ?? next.studyPy, pythonRows, observables });
    setTranslationError(null);
    submission.clearError();
  }
  function loadPreset(preset: Preset) {
    function apply() {
      scope.invalidate();
      setTranslating(false);
      const next = presetSettings(preset);
      setTemplate(preset);
      setInitialPlan(next);
      planner.reset(next);
      setDraft(sourceDraft(preset));
      setTranslated(null);
      setDetached(0);
      setEdited(false);
      setTranslationError(null);
      setGeneration(value => value + 1);
      restoreFocus.current = true;
      setStepIndex(0);
      submission.clearError();
    }
    if (!changed) return apply();
    setConfirmation({
      title: "Zastąpić bieżący szkic?", message: "Wczytanie szablonu zastąpi edytowane pliki, kryteria i ustawienia wariantów.",
      confirmLabel: "Zastąp szkic", apply,
    });
  }

  async function translate(target: number, replaceScript = false) {
    if (readOnly) return;
    const current = scope.begin();
    setTranslating(true);
    setTranslationError(null);
    try {
      if (!draft.mx3.trim()) throw new Error("Wpisz skrypt MuMax3 w pliku reference.mx3.");
      const result = await testlabApi.translateMx3(draft.mx3);
      if (!current()) return;
      const failure = mx3ImportFailure(result);
      if (failure) throw new Error(failure);
      const previous = mx3ExpectsToWizardCriteria(translated?.result.extracted_expects ?? []);
      const rebased = reconcileWizardCriteria(draft.mx3Rows, previous, mx3ExpectsToWizardCriteria(result.extracted_expects));
      const conflict = draft.editedPython && mx3ScriptConflict(python, result.study_py);
      const apply = (keepScript: boolean) => {
        setTranslated({ source: draft.mx3, result });
        setDetached(rebased.detached);
        setDraft({ ...draft, python: keepScript ? python : result.study_py, editedPython: keepScript, mx3Rows: rebased.rows });
        showStep(target);
      };
      if (replaceScript && conflict) {
        setConfirmation({
          title: "Zastąpić kod w scenario.py?",
          message: "Nowa translacja usunie ręczne zmiany w skrypcie. Zachowamy ustawienia dopasowanych kryteriów.",
          confirmLabel: "Zastąp skrypt", apply: () => apply(false),
        });
      } else {
        apply(conflict);
      }
    } catch (reason) {
      if (!current()) return;
      setTranslationError(reason instanceof Error ? reason.message : String(reason));
      showStep(steps.findIndex(item => item.id === "translate"));
    } finally {
      if (current()) setTranslating(false);
    }
  }
  function selectStep(index: number) {
    const target = steps[index];
    if (!target || busy || index === stepIndex) return;
    if (target.id !== "source" && mx3 && !translation) return void translate(index);
    showStep(index);
  }

  function finish(launch: boolean) {
    void submission.submit(launch ? "launch" : "save", async key => {
      if (sourceIssue) throw new Error(sourceIssue);
      if (mx3 && !translation) throw new Error("Odśwież translację skryptu .mx3 przed zapisem.");
      const numeric = buildAssertionsFromWizardCriteria(rows, "run_study", ["solver_ok"], draft.kind);
      const plan = await planner.recheck();
      if (launch && !plan.runnable_simulations) throw new Error("Wybierz przynajmniej jeden dostępny wariant.");
      const files: Record<string, string> = {};
      if (mx3) files["reference.mx3"] = draft.mx3;
      if (draft.observables.trim()) files["observables.py"] = draft.observables;
      for (const job of plan.jobs) {
        if (!job.blocked && job.script_filename && !["scenario.py", "reference.mx3"].includes(job.script_filename)) {
          files[job.script_filename] = job.effective_script;
        }
      }
      const variants = planner.request.variants;
      const hasFem = variants.some(v => v.enabled && v.spec.discretization === "fem");
      const hasGpu = variants.some(v => v.enabled && v.spec.device === "gpu");
      const input: ScenarioDraftInput = {
        scenario_id: id, title: draft.title.trim() || id, goal: draft.goal.trim() || "Badanie fizyczne FullMagValid v3",
        mode: "solver_headless", target: "fullmag-solver",
        profile: hasGpu ? "fullmag-solver-gpu" : "fullmag-solver-cpu", timeout_s: 3600,
        test_level: "physics_validation", purposes: ["parity", "convergence", "regression"],
        product_area: hasFem ? "fem" : "fdm", evidence_tier: "runtime_solver", execution_adapter: "fullmag_solver",
        source_kind: draft.kind, study_family: draft.family, default_variants: variants,
        fidelity_diagnostics: translation?.diagnostics ?? [], entrypoint_source: python, package_files: files,
        steps: [{
          step_id: "run_study",
          action: "Wykonaj warianty solverowe (FDM/FEM/MuMax3) i zbierz obserwable oraz serie czasowe.",
        }],
        assertions: [{
          assertion_id: "solver_ok", step_id: "run_study", kind: "solver.completed",
          description: "Wykonanie solvera zakończone zgodnie z żądaną specyfikacją bez cichego fallbacku.",
        }, ...numeric, ...(mx3 ? [] : draft.fixedAssertions.map(rule => ({ ...rule, step_id: "run_study" })))],
      };
      const saved = await testlabApi.createScenarioDraft(input, key(input));
      const count = formatPolishCount(plan.runnable_simulations, ["symulacja", "symulacje", "symulacji"]);
      return {
        saved, scenarioId: saved.scenario.scenario_id,
        campaign: launch ? {
          ...campaignSettings(planner.request, revision), version_id: saved.version.version_id, title: `${saved.version.manifest.title} (${count})`,
        } : undefined,
      };
    });
  }

  if (submission.recovery) return submission.recovery;

  const canSave = !sourceIssue && Boolean(planner.plan) && !busy;
  const scripts = {
    mx3: draft.mx3, python,
    onMx3: (value: string) => {
      if (value === draft.mx3) return;
      scope.invalidate();
      setTranslating(false);
      setTranslationError(null);
      edit({ mx3: value });
    },
    onPython: (value: string) => {
      if (value !== python) edit({ python: value, editedPython: value !== translated?.result.study_py });
    },
  };
  const idIssue = (draft.id || draft.title) && identityIssue?.field === "id" ? identityIssue.message : null;

  return (
    <div className="tl-wizard" data-testid="study-wizard">
      <div className="tl-surface-card">
        <div className="tl-plan-line tl-plan-line--spread tl-wizard-head">
          <h2 className="tl-plan-title"><FlaskConical size={18} aria-hidden="true" /> Nowe badanie fizyczne</h2>
          <span className="tl-plan-help" role="status">Krok {step.number} z {steps.length} · {stepLabels[step.id]}</span>
        </div>
        <nav className="tl-wizard-stepper" aria-label="Etapy kreatora badania" ref={stepHeader}>
          <ol className="tl-wizard-stepper__list">
            {steps.map((item, index) => (
              <li className="tl-wizard-stepper__item" key={item.id}>
                <button type="button" className={`tl-wizard-step-btn ${index === stepIndex ? "tl-wizard-step-btn--active" : ""}`}
                  id={`wizard-step-${item.id}`} data-testid={`wizard-step-${item.id}`} disabled={busy || (readOnly && mx3 && !translation && item.id !== "source")}
                  aria-current={index === stepIndex ? "step" : undefined} onClick={() => selectStep(index)}>
                  <span className="tl-wizard-step-num">{item.number}</span>{stepLabels[item.id]}
                </button>
              </li>
            ))}
          </ol>
        </nav>

        {translating && <p className="tl-plan-wait" role="status">Trwa translacja skryptu MuMax3…</p>}
        <div key={generation} className="tl-wizard-body" data-testid={`wizard-panel-${step.id}`}
          ref={panel} tabIndex={-1} role="region" aria-labelledby={`wizard-step-${step.id}`} inert={busy}>
          {step.id === "source" && (
            <>
              <div className="tl-plan-line tl-wizard-presets" role="group" aria-label="Szablony badania">
                <span className="tl-plan-label">Szablon</span>
                <button type="button" className="fm-button fm-button--ghost" onClick={() => loadPreset("clean")}
                  data-testid="wizard-preset-clean"><RotateCcw size={14} aria-hidden="true" /> Czysty szablon</button>
                <button type="button" className="fm-button fm-button--secondary" onClick={() => loadPreset("anisenergy")}
                  data-testid="wizard-preset-anisenergy">Anisenergy · MuMax3</button>
                <button type="button" className="fm-button fm-button--secondary" onClick={() => loadPreset("regional")}
                  data-testid="wizard-preset-regional">Regional Exchange · Python</button>
              </div>

              <div className="tl-wizard-identity">
                <div className="tl-field tl-wizard-title-field">
                  <label className="tl-label" htmlFor="wiz-title">Tytuł badania</label>
                  <input id="wiz-title" className="tl-input" placeholder="Np. Relaksacja 16 × 16 × 1" value={draft.title}
                    aria-invalid={identityIssue?.field === "title"} aria-describedby={identityIssue?.field === "title" ? "wiz-title-issue" : undefined}
                    maxLength={160} onChange={event => edit({ title: event.target.value })} />
                  {identityIssue?.field === "title" && <small className="tl-plan-issue" id="wiz-title-issue">{identityIssue.message}</small>}
                </div>
                <div className="tl-field">
                  <label className="tl-label" htmlFor="wiz-id">Identyfikator</label>
                  <input id="wiz-id" className="tl-input tl-input--mono" placeholder={id || "Automatycznie z tytułu"}
                    value={draft.id} onChange={event => edit({ id: event.target.value })} spellCheck={false}
                    aria-describedby="wiz-id-hint" aria-invalid={Boolean(idIssue)} />
                  <small id="wiz-id-hint" className={idIssue ? "tl-plan-issue" : "tl-plan-help"}>
                    {idIssue || (id ? `W katalogu · ${id}` : "Podaj tytuł lub własny identyfikator.")}
                  </small>
                </div>
                <div className="tl-field">
                  <label className="tl-label" htmlFor="wiz-family">Rodzina badania</label>
                  <select id="wiz-family" className="tl-select" value={draft.family} onChange={event => edit({ family: event.target.value })}>
                    <option value="anisotropy_energy">Anizotropia i zachowanie energii</option>
                    <option value="exchange_convergence">Wymiana i zbieżność przestrzenna</option>
                    <option value="mumax_parity">Parytet MuMax3 / Fullmag</option>
                    <option value="demag_fem">Demagnetyzacja i FEM / Airbox</option>
                    <option value="dynamics_llg">Dynamika LLG i relaksacja</option>
                  </select>
                </div>
                <div className="tl-field tl-wizard-goal-field">
                  <label className="tl-label" htmlFor="wiz-goal">Cel naukowy</label>
                  <input id="wiz-goal" className="tl-input" value={draft.goal} maxLength={2000}
                    aria-invalid={identityIssue?.field === "goal"} aria-describedby={identityIssue?.field === "goal" ? "wiz-goal-issue" : undefined}
                    placeholder="Np. Porównanie końcowej magnetyzacji z MuMax3" onChange={event => edit({ goal: event.target.value })} />
                  {identityIssue?.field === "goal" && <small className="tl-plan-issue" id="wiz-goal-issue">{identityIssue.message}</small>}
                </div>
              </div>
              <div className="tl-wizard-source-options" role="group" aria-label="Źródło badania">
                <button type="button" className="tl-mode-tile" data-tone="physics" aria-pressed={mx3}
                  data-testid="wizard-source-mx3" onClick={() => changeKind("mx3")}>
                  <span className="tl-mode-tile__icon"><Wand2 size={17} aria-hidden="true" /></span>
                  <span><span className="tl-mode-tile__title">MuMax3 (.mx3)</span>
                    <span className="tl-mode-tile__desc">Przetłumacz skrypt i porównaj wyniki z MuMax3.</span></span>
                </button>
                <button type="button" className="tl-mode-tile" data-tone="physics" aria-pressed={!mx3}
                  data-testid="wizard-source-python" onClick={() => changeKind("fullmag_python")}>
                  <span className="tl-mode-tile__icon"><Code2 size={17} aria-hidden="true" /></span>
                  <span><span className="tl-mode-tile__title">Python Fullmaga</span>
                    <span className="tl-mode-tile__desc">Przejdź ze skryptu bezpośrednio do wariantów.</span></span>
                </button>
              </div>
              <WizardSourceEditors key={draft.kind} {...scripts} kind={draft.kind} observables={draft.observables}
                onObservables={value => edit({ observables: value })} onReturnToMx3={() => changeKind("mx3")} />
            </>
          )}

          {stale && (
            <p className="tl-fidelity-banner tl-fidelity-banner--warn" role="status" data-testid="wizard-stale-criteria">
              Zmieniono reference.mx3. Odśwież translację przed zapisem. Kreator zachowa ręczne tolerancje dopasowanych kryteriów.
            </p>
          )}
          {step.id === "translate" && (
            <WizardTranslationEditors {...scripts} translation={translation} stale={stale} translating={translating}
              airbox={planner.settings.airbox} error={translationError} draftCount={rows.length}
              editedPython={draft.editedPython} onTranslate={replaceScript => void translate(stepIndex, replaceScript)}
              onRestore={() => {
                if (!translation) return;
                setConfirmation({
                  title: "Przywrócić kryteria z .mx3?",
                  message: "Przywrócisz wartości i tolerancje z ostatniej translacji. Osobno dodane kryteria pozostaną bez zmian.",
                  confirmLabel: "Przywróć kryteria",
                  apply: () => edit({ mx3Rows: replaceWizardMx3Criteria(rows, translation.extracted_expects) }),
                });
              }} />
          )}
          {mx3 && detached > 0 && (
            <p className="tl-fidelity-banner tl-fidelity-banner--warn" role="status">
              Sprawdź kryteria zachowane jako ręczne ({detached}). Po edycji .mx3 nie udało się ich jednoznacznie dopasować.
            </p>
          )}
          {(step.id === "source" || step.id === "translate") && (
            <>
              <StudyWizardCriteria rows={rows} sourceKind={draft.kind} mx3={draft.mx3} translated={step.id === "translate"}
                stale={stale} onChange={next => edit(mx3 ? { mx3Rows: next } : { pythonRows: next })} />
              {mx3 && <OracleOptions prefix="wizard" planner={planner} />}
            </>
          )}
          {step.id === "variants" && (
            <>
              <StudyPlanControls prefix="wizard" planner={planner} />
              <StudyPlanScripts prefix="wizard" planner={planner} />
            </>
          )}
          {step.id === "queue" && (
            <>
              <div className="tl-wizard-summary-strip">
                <div>
                  <strong>{draft.title.trim() || id || "Badanie bez tytułu"}</strong>
                  <p className="tl-plan-help">{mx3 ? "MuMax3 → Fullmag" : "Python Fullmaga"}
                    {" · "}{formatPolishCount(rows.length, ["kryterium", "kryteria", "kryteriów"])}
                    {draft.observables.trim() && " · observables.py"}</p>
                </div>
                <button type="button" className="fm-button fm-button--secondary" onClick={() => showStep(0)}>Edytuj źródło</button>
              </div>
              {sourceIssue && <p className="tl-plan-issue" role="alert">{sourceIssue}</p>}
              {targetIssue && <p className="tl-plan-issue">{targetIssue}</p>}
              {translation && mx3ImportSummary(translation).needsReview && (
                <button type="button" className="fm-button fm-button--secondary" onClick={() => showStep(1)}>
                  Sprawdź analizę .mx3
                </button>
              )}
              <details className="tl-wizard-target">
                <summary>Wybierz rewizję do uruchomienia</summary>
                {props.revisionControls}
              </details>
              <StudyPlanQueue prefix="wizard" planner={planner} revision={revision} environments={props.environments} />
            </>
          )}
        </div>

        {submission.feedback}
        <div className="tl-wizard-footer">
          <div className="tl-plan-line">
            <button type="button" className="fm-button fm-button--ghost" disabled={submission.busy} onClick={props.onCancel}>Anuluj</button>
            {stepIndex > 0 && (
              <button type="button" className="fm-button fm-button--secondary" disabled={busy} onClick={() => showStep(stepIndex - 1)}>
                <ArrowLeft size={14} aria-hidden="true" /> Wstecz
              </button>
            )}
          </div>
          {step.id !== "queue" ? (
            <button type="button" className="fm-button fm-button--primary" data-testid="wizard-next-btn"
              disabled={busy || (step.id === "variants" && !planner.plan) || (readOnly && mx3 && !translation)} onClick={() => selectStep(stepIndex + 1)}>
              {translating ? "Tłumaczenie…" : `Dalej · ${stepLabels[steps[stepIndex + 1]!.id]}`}
              <ArrowRight size={14} aria-hidden="true" />
            </button>
          ) : (
            <div className="tl-plan-line">
              <button type="button" className="fm-button fm-button--secondary" disabled={!canSave}
                onClick={() => finish(false)} data-testid="wizard-save-only-btn">
                <Save size={14} aria-hidden="true" />{submission.action === "save" ? "Zapisywanie…" : "Zapisz badanie"}
              </button>
              <button type="button" className="fm-button fm-button--primary"
                disabled={!canSave || !planner.plan?.runnable_simulations || Boolean(targetIssue)}
                onClick={() => finish(true)} data-testid="wizard-launch-campaign-btn">
                <Play size={14} aria-hidden="true" />{submission.action === "launch" ? "Uruchamianie…" : "Zapisz i uruchom"}
              </button>
            </div>
          )}
        </div>
      </div>
      {!readOnly && confirmation && (
        <ConfirmDialog open destructive title={confirmation.title} message={confirmation.message} confirmLabel={confirmation.confirmLabel}
          onCancel={() => setConfirmation(null)} onConfirm={() => { setConfirmation(null); confirmation.apply(); }} />
      )}
    </div>
  );
}

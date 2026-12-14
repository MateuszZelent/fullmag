import { Box, RefreshCw, SlidersHorizontal } from "lucide-react";
import type { FemAirboxConfig, LlgIntegratorChoice, StudyVariantConfigRecord } from "@testlab/contracts";
import { airboxNumber, classifyPlan, type AirboxField } from "../model/studyPlan";
import { formatPolishCount } from "../model/studyStudioModel";
import { NumericDraftInput } from "./NumericDraftInput";
import type { StudyPlanner, SweepPreset } from "./useStudyPlanner";

export interface PlannerProps {
  readonly prefix: "study" | "wizard";
  readonly planner: StudyPlanner;
}

export function OracleOptions({ prefix, planner }: PlannerProps) {
  const { request, requiresOracle, setOracle, sweep } = planner;
  const included = Boolean(request.include_mumax3_oracle);
  const hasSweep = sweep.points.length > 0 && !sweep.issue;
  return (
    <fieldset className="tl-fieldset tl-fieldset--oracle"
      data-testid={prefix === "wizard" ? "wizard-mumax3-options" : "study-mumax3-oracle-fieldset"}>
      <legend className="tl-fieldset__legend">Referencja MuMax3 Oracle</legend>
      <div className="tl-checkbox-grid">
        <label className="tl-check-card">
          <input type="checkbox" name="include_mumax3_oracle" checked={included} disabled={requiresOracle}
            onChange={event => setOracle({ requested: event.target.checked })} data-testid={`${prefix}-opt-mumax3-oracle`} />
          <span>
            <strong>Porównaj z MuMax3</strong>
            <small>{requiresOracle ? "Kryteria wymagają referencji MuMax3." : "Użyj reference.mx3 jako wzorca na GPU (CUDA FP32)."}</small>
          </span>
        </label>
        <label className="tl-check-card">
          <input type="checkbox" name="mumax3_include_sweep" checked={Boolean(request.mumax3_include_sweep)}
            disabled={!included || !hasSweep} onChange={event => setOracle({ sweep: event.target.checked })} />
          <span>
            <strong>Referencja dla każdego punktu</strong>
            <small>{hasSweep ? "Każda wartość parametru otrzyma własny przebieg MuMax3." : "Wybierz serię w ustawieniach wariantów."}</small>
          </span>
        </label>
        <label className="tl-check-card">
          <input type="checkbox" name="mumax3_force_rerun" checked={Boolean(request.mumax3_force_rerun)}
            disabled={!included} onChange={event => setOracle({ rerun: event.target.checked })} />
          <span>
            <strong>Przelicz ponownie</strong>
            <small>Pomiń zapisany wynik dla tego skryptu i wersji MuMax3.</small>
          </span>
        </label>
      </div>
    </fieldset>
  );
}

const sweepLabels: Record<SweepPreset, string> = {
  none: "Jeden punkt",
  dt_fs: "Δt · 40 / 20 / 10 fs",
  nx_grid: "nx · 8 / 16 / 32",
  custom: "Własny parametr",
};

function SweepOptions({ prefix, planner }: PlannerProps) {
  const { settings: { preset, custom }, sweep, setCustom } = planner;
  const id = prefix === "wizard" ? "wiz-sw" : "st-sw";
  function input(key: "name" | "unit" | "values", suffix: string, label: string) {
    const field = key === "values" ? "text" : key;
    const invalid = sweep.issue?.field === key;
    return (
      <div className="tl-field">
        <label className="tl-label" htmlFor={`${id}-${suffix}`}>{label}</label>
        <input id={`${id}-${suffix}`} className="tl-input tl-input--mono" value={custom[field]} spellCheck={false}
          aria-invalid={invalid} aria-describedby={invalid ? `${id}-issue` : field === "text" ? `${id}-hint` : undefined}
          onChange={event => setCustom({ [field]: event.target.value })} />
      </div>
    );
  }
  return (
    <fieldset className="tl-fieldset">
      <legend className="tl-fieldset__legend">Seria parametrów (sweep)</legend>
      <div className="tl-sweep-row">
        {(Object.keys(sweepLabels) as SweepPreset[]).map(key => {
          const slug = prefix === "wizard" && key === "none" ? "single"
            : prefix === "wizard" && key === "nx_grid" ? "nx_spatial" : key;
          return (
            <label key={key} className="tl-radio-pill">
              <input type="radio" name={`${prefix}-sweep-preset`} value={key} checked={preset === key}
                onChange={() => planner.setPreset(key)} data-testid={`${prefix}-sweep-${slug}`} />
              <span>{sweepLabels[key]}</span>
            </label>
          );
        })}
      </div>
      {preset === "custom" && (
        <>
          <div className="tl-plan-fields tl-plan-fields--sweep">
            {input("name", "name", "Parametr w skrypcie")}
            {input("unit", "unit", "Jednostka (opcjonalna)")}
            {input("values", "vals", "Wartości")}
          </div>
          <p className="tl-plan-help" id={`${id}-hint`}>
            Oddziel liczby spacją lub przecinkiem. Użyj kropki dziesiętnej, np. 1.5, 2, 2.5.
            Sprawdź zmianę parametru w wygenerowanych skryptach.
          </p>
          {sweep.issue ? <p className="tl-plan-issue" id={`${id}-issue`}>{sweep.issue.message}</p> : (
            <p className="tl-plan-help">{formatPolishCount(sweep.points.length, ["punkt", "punkty", "punktów"])} na wariant</p>
          )}
        </>
      )}
    </fieldset>
  );
}

const numbers: Record<AirboxField, { suffix: string; label: string; hint?: string }> = {
  hmax_nm: { suffix: "hmax", label: "h_max (nm)" },
  hmin_nm: { suffix: "hmin", label: "h_min (nm)", hint: "Domyślnie 2 nm" },
  padding_factor: { suffix: "pad", label: "Rozmiar Airbox (× model)" },
  growth_rate: { suffix: "grow", label: "Współczynnik wzrostu" },
  field_atol: { suffix: "atol", label: "field_atol (A/m)", hint: "Domyślnie 1000" },
  field_rtol: { suffix: "rtol", label: "field_rtol", hint: "Domyślnie 0,02" },
  max_dofs: { suffix: "dofs", label: "Limit stopni swobody", hint: "Bez limitu P2" },
  optimize_iterations: { suffix: "iterations", label: "Iteracje optymalizacji", hint: "Domyślnie" },
};

function AirboxNumericField({ prefix, planner, field }: PlannerProps & { field: AirboxField }) {
  const { settings: { airbox, drafts } } = planner;
  const meta = numbers[field];
  const id = `${prefix === "wizard" ? "wiz" : "st"}-ab-${meta.suffix}`;
  const currentNum = typeof airbox[field] === "number" ? airbox[field] : null;
  const raw = drafts[field] ?? String(airbox[field] ?? "");
  const issue = drafts[field] == null ? null : airboxNumber(field, raw).issue;
  const autoSize = field === "hmax_nm" && airbox.mode === "auto";
  const isInt = field === "max_dofs" || field === "optimize_iterations";
  return (
    <div className="tl-field">
      <label className="tl-label" htmlFor={id}>{autoSize ? "Limit pilota h_max (nm)" : meta.label}</label>
      <NumericDraftInput
        id={id}
        name={`airbox_${field}`}
        className="tl-input tl-input--mono"
        value={currentNum}
        rawDraft={raw}
        integer={isInt}
        inputMode={isInt ? "numeric" : field.startsWith("field_") ? "text" : "decimal"}
        placeholder={meta.hint}
        ariaInvalid={Boolean(issue)}
        ariaDescribedBy={issue ? `${id}-issue` : `${prefix}-airbox-hint`}
        onDraftChange={next => planner.setNumber(field, next)}
        onFinish={revert => planner.finishNumber(field, revert)}
        onCommit={next => planner.updateAirbox({ [field]: next } as Partial<FemAirboxConfig>)}
      />
      {issue && <small className="tl-plan-issue" id={`${id}-issue`}>{issue}</small>}
    </div>
  );
}

function AirboxOptions({ prefix, planner }: PlannerProps) {
  const { settings: { airbox }, updateAirbox } = planner;
  const id = prefix === "wizard" ? "wiz-ab" : "st-ab";
  return (
    <fieldset className="tl-fieldset tl-fieldset--fem" data-testid={`${prefix}-fem-airbox-panel`}>
      <legend className="tl-fieldset__legend"><Box size={14} aria-hidden="true" /> Airbox FEM</legend>
      <div className="tl-plan-line">
        <div className="tl-segmented" role="group" aria-label="Dobór parametrów Airbox">
          {(["auto", "manual"] as const).map(mode => (
            <button type="button" className="tl-segmented__btn" key={mode} aria-pressed={airbox.mode === mode}
              data-testid={`${prefix}-airbox-mode-${mode}`} onClick={() => updateAirbox({ mode })}>
              {mode === "auto" ? "Automatyczny" : "Ręczny"}
            </button>
          ))}
        </div>
        <p className="tl-plan-help" id={`${prefix}-airbox-hint`}>Enter zatwierdza liczbę. Esc przywraca ostatnią wartość.</p>
      </div>
      <div className="tl-plan-fields">
        <div className="tl-field">
          <label className="tl-label" htmlFor={`${id}-bound`}>Warunek brzegowy</label>
          <select id={`${id}-bound`} name="airbox_boundary" className="tl-select" value={airbox.boundary}
            onChange={event => updateAirbox({ boundary: event.target.value as FemAirboxConfig["boundary"] })}>
            <option value="poisson_robin">Poisson-Robin</option>
            <option value="poisson_dirichlet">Poisson-Dirichlet</option>
          </select>
        </div>
        {planner.fields.filter(field => field !== "optimize_iterations").map(field => (
          <AirboxNumericField key={field} field={field} prefix={prefix} planner={planner} />
        ))}
        <div className="tl-field">
          <label className="tl-label" htmlFor={`${id}-opt`}>Optymalizacja siatki</label>
          <select id={`${id}-opt`} name="airbox_optimize" data-testid={`${prefix}-airbox-optimize`}
            className="tl-select" value={airbox.optimize ?? "Netgen"}
            onChange={event => updateAirbox({ optimize: event.target.value as FemAirboxConfig["optimize"] })}>
            <option value="Netgen">Netgen</option>
            <option value="Gmsh">Gmsh</option>
            <option value="None">Wyłączona</option>
          </select>
        </div>
        {airbox.optimize !== "None" && <AirboxNumericField field="optimize_iterations" prefix={prefix} planner={planner} />}
      </div>
      {airbox.mode === "auto" && (
        <label className="tl-plan-force">
          <input type="checkbox" data-testid={`${prefix}-airbox-force`} checked={Boolean(airbox.force)}
            onChange={event => updateAirbox({ force: event.target.checked })} />
          <span><strong>Wymuś automatyczny dobór.</strong> Pozwól nadpisać limity rozmiaru, gradacji i warstw cienkiej błony.</span>
        </label>
      )}
    </fieldset>
  );
}

function variantDescription(variant: StudyVariantConfigRecord) {
  const { spec } = variant;
  const demag = spec.fem_demag === "poisson_robin" ? "Poisson-Robin"
    : spec.fem_demag === "poisson_dirichlet" ? "Poisson-Dirichlet"
    : spec.fem_demag === "fredkin_koehler" ? "Fredkin-Koehler" : null;
  const precision = spec.precision === "single" ? "FP32" : "FP64";
  const title = variant.label.toUpperCase();
  return [spec.discretization?.toUpperCase().replace("_", " "), spec.device.toUpperCase(), precision,
    demag, spec.integrator?.toUpperCase()].filter(item => item && !title.includes(item.toUpperCase())).join(" · ");
}

export function PlanFeedback({ planner }: Pick<PlannerProps, "planner">) {
  if (planner.error) return (
    <div className="tl-alert tl-alert--danger tl-plan-line" role="alert">
      <span>Nie udało się wygenerować planu. {planner.error}</span>
      <button type="button" className="fm-button fm-button--secondary" onClick={planner.refresh}>Ponów</button>
    </div>
  );
  if (planner.issue) return <p className="tl-plan-issue" role="status">{planner.issue}</p>;
  if (planner.pendingEdit) return <p className="tl-plan-help">Zatwierdź wartość, aby odświeżyć plan.</p>;
  return null;
}

export function StudyPlanControls({ prefix, planner }: PlannerProps) {
  const { settings: { variants }, plan, pending } = planner;
  const counts = plan && classifyPlan(plan);
  const integrators = new Set(variants.filter(v => v.spec.engine === "fullmag").map(v => v.spec.integrator ?? ""));
  const integrator = integrators.size === 1 ? [...integrators][0] : "";
  const heading = `${prefix}-variants-form-heading`;
  const selected = variants.filter(v => v.enabled);
  return (
    <section className="tl-plan-section" aria-labelledby={heading}>
      <div className="tl-plan-line tl-plan-line--spread">
        <h3 id={heading} className="tl-plan-title"><SlidersHorizontal size={16} aria-hidden="true" /> Warianty solverów</h3>
        <div className="tl-plan-line">
          <span className="tl-plan-count" role="status" data-testid={prefix === "wizard" ? "wizard-sim-counter" : "study-variants-sim-counter"}>
            {pending ? "Obliczanie planu…" : counts
              ? `Do uruchomienia · ${formatPolishCount(counts.runnable, ["symulacja", "symulacje", "symulacji"])}`
              : "Plan niedostępny"}
          </span>
          <button type="button" className="fm-button fm-button--secondary" disabled={!plan || pending}
            onClick={planner.refresh} data-testid={`${prefix}-variants-regenerate-btn`}>
            <RefreshCw size={14} aria-hidden="true" className={pending ? "tl-spin" : undefined} /> Odśwież plan
          </button>
        </div>
      </div>
      <fieldset className="tl-fieldset">
        <legend className="tl-fieldset__legend">Fullmag · wybrano {selected.length} z {variants.length}</legend>
        <div className="tl-variant-grid">
          {variants.map(variant => (
            <label key={variant.variant_id} className={`tl-variant-card ${variant.enabled ? "tl-variant-card--active" : ""}`}
              data-testid={`${prefix}-variant-${variant.variant_id}`}>
              <input type="checkbox" name={`variant_${variant.variant_id}`} checked={variant.enabled}
                onChange={event => planner.patchVariant(variant.variant_id, { enabled: event.target.checked })} />
              <span>
                <strong>{variant.label}</strong>
                <small>{variantDescription(variant)}</small>
                {variant.override_script != null && <small className="tl-plan-manual">Własny skrypt</small>}
              </span>
            </label>
          ))}
        </div>
        <div className="tl-plan-line tl-plan-integrator">
          <label className="tl-label" htmlFor={`${prefix}-var-integrator`}>Integrator LLG</label>
          <select id={`${prefix}-var-integrator`} className="tl-select" name="integrator"
            data-testid={`${prefix}-integrator`} value={integrator} aria-describedby={`${prefix}-integrator-hint`}
            onChange={event => planner.applyIntegrator(event.target.value as LlgIntegratorChoice)}>
            {!integrator && <option value="" disabled>{integrators.size > 1 ? "Różne ustawienia" : "Zgodnie ze skryptem"}</option>}
            {["rk4", "rk45", "rk23", "heun", "abm3"].map(key => <option value={key} key={key}>{key.toUpperCase()}</option>)}
          </select>
          <p className="tl-plan-help" id={`${prefix}-integrator-hint`}>Zmiana obejmuje wszystkie generowane skrypty Fullmaga.</p>
        </div>
        {counts && (
          <p className="tl-plan-help" data-testid={`${prefix}-planner-block-summary`}>
            Wybrane i zablokowane · {counts.blocked} · Niedostępne w katalogu · {counts.disabled.length}
          </p>
        )}
        {counts && counts.blocked > 0 && (
          <p className="tl-plan-issue">Wybrane i zablokowane · {counts.blocked}. Przyczyny znajdziesz w planie kampanii.</p>
        )}
        {counts && counts.disabled.length > 0 && (
          <details className="tl-plan-details" data-testid={`${prefix}-locked-capabilities`}>
            <summary>Niedostępne w katalogu · {counts.disabled.length}</summary>
            <ul>{counts.disabled.map(cell => <li key={cell.cell_id}><strong>{cell.label}</strong> {cell.reason}</li>)}</ul>
          </details>
        )}
      </fieldset>
      {planner.hasAirbox && <AirboxOptions prefix={prefix} planner={planner} />}
      <SweepOptions prefix={prefix} planner={planner} />
      {planner.request.reference_mx3 != null && <OracleOptions prefix={prefix} planner={planner} />}
      {!planner.sweep.issue && <PlanFeedback planner={planner} />}
    </section>
  );
}

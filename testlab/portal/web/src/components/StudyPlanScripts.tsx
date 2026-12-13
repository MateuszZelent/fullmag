import { Columns2, FileCode2, RotateCcw } from "lucide-react";
import { useState } from "react";
import type { StudyVariantConfigRecord } from "@testlab/contracts";

import { resolveComparePairSelection } from "../model/v3Helpers";
import { ConfirmDialog } from "./ConfirmDialog";
import { FullmagCodeEditor } from "./FullmagCodeEditor";
import type { PlannerProps } from "./StudyPlanControls";

interface Script {
  key: string;
  label: string;
  kind: "reference" | "base" | "variant";
  variant?: StudyVariantConfigRecord;
}

export function StudyPlanScripts({ prefix, planner, entrypoint = "scenario.py" }: PlannerProps & { entrypoint?: string }) {
  const { request, plan, pending } = planner;
  const [active, setActive] = useState("");
  const [compare, setCompare] = useState(false);
  const [left, setLeft] = useState("");
  const [right, setRight] = useState("");
  const [points, setPoints] = useState<Record<string, string>>({});
  const [reset, setReset] = useState<StudyVariantConfigRecord | null>(null);
  const scripts: Script[] = [];
  if (request.reference_mx3?.trim()) scripts.push({
    key: "__mumax3_oracle__", label: request.include_mumax3_oracle ? "MuMax3 Oracle" : "reference.mx3", kind: "reference",
  });
  for (const variant of request.variants) {
    if (variant.enabled) scripts.push({ key: variant.variant_id, label: variant.label, kind: "variant", variant });
  }
  if (request.study_py.trim()) scripts.push({ key: "__base_study__", label: entrypoint, kind: "base" });
  const selected = scripts.find(script => script.key === active) ?? scripts.find(script => script.variant) ?? scripts[0];
  const pair = resolveComparePairSelection(scripts, left, right, scripts[0]?.key ?? "");
  const comparing = compare && scripts.length > 1;

  function pane(script: Script, side?: "left" | "right") {
    const { variant, key, kind } = script;
    const jobs = plan?.jobs.filter(job => kind === "reference"
      ? job.spec.engine === "mumax3" : job.variant_id === variant?.variant_id) ?? [];
    const job = jobs.find(item => item.node_id === points[key]) ?? jobs[0];
    const manual = variant?.override_script != null;
    const reference = kind === "reference";
    const original = reference && !request.mumax3_include_sweep;
    // A pending plan must never turn the base script into a variant override.
    const value = kind === "base" ? request.study_py : original ? request.reference_mx3
      : variant?.override_script ?? job?.effective_script;
    const context = side === "left" ? "Lewy skrypt" : side === "right" ? "Prawy skrypt" : "Skrypt";
    const file = kind === "base" ? entrypoint : original ? "reference.mx3" : job?.script_filename;
    const status = manual ? "Własny skrypt" : variant ? "Wygenerowany" : "Tylko odczyt";
    return (
      <div className="tl-field tl-plan-pane" key={side ?? "single"}>
        {side && (
          <label className="tl-label">
            {context}
            <select className="tl-select" data-testid={`${prefix}-compare-${side}-select`} value={key}
              onChange={event => {
                const next = event.target.value;
                if (side === "left") {
                  if (next === pair.rightKey) setRight(pair.leftKey);
                  setLeft(next);
                } else {
                  if (next === pair.leftKey) setLeft(pair.rightKey);
                  setRight(next);
                }
              }}>
              {scripts.map(item => <option key={item.key} value={item.key}>{item.label}</option>)}
            </select>
          </label>
        )}
        <div className="tl-plan-line tl-plan-line--spread">
          {jobs.length > 1 && !manual ? (
            <label className="tl-label">
              Punkt serii
              <select className="tl-select" value={job?.node_id} aria-label={`${context} · punkt serii ${script.label}`}
                onChange={event => setPoints({ ...points, [key]: event.target.value })}>
                {jobs.map(item => <option key={item.node_id} value={item.node_id}>{item.spec.sweep_param_value ?? item.label}</option>)}
              </select>
            </label>
          ) : <span className="tl-plan-help">{manual ? "Edycja ręczna" : variant ? "Możesz edytować skrypt" : "Podgląd"}</span>}
          {manual && variant && (
            <button type="button" className="fm-button fm-button--secondary" onClick={() => setReset(variant)}
              aria-label={`Przywróć wygenerowany skrypt · ${variant.label}`}>
              <RotateCcw size={14} aria-hidden="true" /> Przywróć wygenerowany
            </button>
          )}
        </div>
        {value != null ? (
          <FullmagCodeEditor key={`${key}-${points[key] ?? "default"}`}
            language={reference ? "mx3" : "python"} fileLabel={file ?? script.label} statusBadge={status}
            value={value} readOnly={!variant} minHeight={245} maxHeight={480}
            onChange={variant ? code => planner.patchVariant(variant.variant_id, { override_script: code }) : undefined}
            ariaLabel={`${context} · ${script.label}`}
            testId={side ? `${prefix}-compare-${side}-editor` : `${prefix}-variant-script-editor`} />
        ) : (
          <p className="tl-plan-wait" role="status">{pending
            ? "Generowanie skryptu…" : "Podgląd będzie dostępny po poprawieniu planu."}</p>
        )}
        {job?.blocked && <p className="tl-plan-issue">{job.block_reason ?? "Wybrany wariant jest zablokowany."}</p>}
      </div>
    );
  }

  return (
    <section className="tl-plan-section" aria-labelledby={`${prefix}-scripts-title`} data-testid={`${prefix}-generated-scripts-card`}>
      <div className="tl-plan-line tl-plan-line--spread">
        <h3 className="tl-plan-title" id={`${prefix}-scripts-title`}><FileCode2 size={16} aria-hidden="true" /> Skrypty wariantów</h3>
        <div className="tl-segmented" role="group" aria-label="Widok skryptów">
          <button type="button" className="tl-segmented__btn" aria-pressed={!comparing}
            onClick={() => setCompare(false)} data-testid={`${prefix}-variants-single-btn`}>Jeden skrypt</button>
          <button type="button" className="tl-segmented__btn" aria-pressed={comparing} disabled={scripts.length < 2}
            onClick={() => setCompare(true)} data-testid={`${prefix}-variants-compare-btn`}>
            <Columns2 size={14} aria-hidden="true" /> Porównaj
          </button>
        </div>
      </div>
      <p className="tl-plan-help">Zmiana kodu zastępuje automatyczne generowanie wybranego wariantu.
        {planner.sweep.points.length > 1 && <strong> Własny skrypt obowiązuje we wszystkich punktach serii.</strong>}</p>
      {comparing ? (
        <div className="tl-split-editor" data-testid={`${prefix}-variants-split-editor`}>
          {pane(scripts.find(script => script.key === pair.leftKey)!, "left")}
          {pane(scripts.find(script => script.key === pair.rightKey)!, "right")}
        </div>
      ) : selected ? (
        <>
          <div className="tl-plan-line tl-plan-script-list" role="group" aria-label="Wybór skryptu">
            {scripts.map(script => (
              <button type="button" key={script.key} aria-pressed={selected.key === script.key}
                data-testid={`${prefix}-script-tab-${script.key}`} onClick={() => setActive(script.key)}>
                {script.label}{script.variant?.override_script != null ? " · własny" : ""}
              </button>
            ))}
          </div>
          {pane(selected)}
        </>
      ) : <p className="tl-plan-help">Wybierz wariant do podglądu.</p>}
      {reset && (
        <ConfirmDialog open destructive title="Przywrócić wygenerowany skrypt?"
          message={`Utracisz ręczne zmiany w wariancie ${reset.label}. Plan zostanie zaktualizowany.`}
          confirmLabel="Przywróć skrypt" onCancel={() => setReset(null)} onConfirm={() => {
            planner.patchVariant(reset.variant_id, { override_script: null });
            setReset(null);
          }} />
      )}
    </section>
  );
}

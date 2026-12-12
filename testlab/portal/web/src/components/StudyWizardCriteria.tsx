import { Plus, RotateCcw, Trash2 } from "lucide-react";
import { useLayoutEffect, useRef, useState } from "react";
import type { StudySourceKind } from "@testlab/contracts";

import { appendWizardOraclePreset, wizardCriterionIssue, type WizardCriterionDraft } from "../model/v3Helpers";

interface CriteriaProps {
  readonly rows: readonly WizardCriterionDraft[];
  readonly sourceKind: StudySourceKind;
  readonly mx3: string;
  readonly translated: boolean;
  readonly stale: boolean;
  readonly onChange: (rows: WizardCriterionDraft[]) => void;
}

type ValueField = "metricKey" | "expectedValue" | "atol" | "rtol" | "unit";

function invalidField(row: WizardCriterionDraft, kind: StudySourceKind) {
  if (row.mode === "oracle_mumax3" && kind !== "mx3") return "mode";
  if (!row.metricKey.trim()) return "metricKey";
  if (row.mode !== "oracle_mumax3" && (!row.expectedValue.trim() || !Number.isFinite(Number(row.expectedValue)))) {
    return "expectedValue";
  }
  for (const field of ["atol", "rtol"] as const) {
    if (!row[field].trim() || !Number.isFinite(Number(row[field])) || Number(row[field]) < 0) return field;
  }
  return !row.unit.trim() ? "unit" : null;
}

export function StudyWizardCriteria({ rows, sourceKind, mx3, translated, stale, onChange }: CriteriaProps) {
  const mx3Mode = sourceKind === "mx3";
  const [undo, setUndo] = useState<{ before: readonly WizardCriterionDraft[]; after: WizardCriterionDraft[]; index: number } | null>(null);
  const [notice, setNotice] = useState("");
  const focusRow = useRef<number | null>(null);
  const fields = useRef(new Map<number, HTMLInputElement>());
  const addButton = useRef<HTMLButtonElement>(null);

  useLayoutEffect(() => {
    if (focusRow.current == null) return;
    (fields.current.get(focusRow.current) ?? addButton.current)?.focus();
    focusRow.current = null;
  }, [rows]);

  function update(index: number, patch: Partial<WizardCriterionDraft>) {
    setNotice("");
    onChange(rows.map((row, i) => index === i ? { ...row, ...patch } : row));
  }
  function add(preset?: "m_average" | "energies") {
    let n = rows.length + 1;
    while (rows.some(row => row.id === `metric_${n}`)) n++;
    const next = preset ? appendWizardOraclePreset(rows, preset, mx3) : [...rows, {
      id: `metric_${n}`, metricKey: "", expectedValue: "", atol: "", rtol: "0", unit: "1",
    }];
    if (next.length === rows.length) {
      setNotice("Te obserwable są już w tabeli.");
      return;
    }
    setNotice("");
    focusRow.current = rows.length;
    onChange(next);
  }
  function remove(index: number) {
    const after = rows.filter((_, i) => i !== index);
    setUndo({ before: rows, after, index });
    setNotice("");
    focusRow.current = Math.min(index, after.length - 1);
    onChange(after);
  }

  return (
    <fieldset className="tl-fieldset tl-wizard-criteria" data-testid="wizard-criteria-fieldset">
      <legend className="tl-fieldset__legend">Kryteria liczbowe ({rows.length})</legend>
      <p className="tl-plan-help">
        {mx3Mode ? "Wybierz stałą wartość, wynik MuMax3 lub użyj expect() w skrypcie. " : "Wpisz wartości oczekiwane dla pól observables.json. "}
        Tolerancja bezwzględna (atol) ma jednostkę obserwabli, względna (rtol) jest bezwymiarowa.
      </p>
      <div className="tl-plan-line">
        {mx3Mode && (
          <>
            <button type="button" className="fm-button fm-button--secondary" onClick={() => add("m_average")}
              data-testid="wizard-preset-oracle-m-avg-btn">
              <Plus size={14} aria-hidden="true" /> m.average() z MuMax3
            </button>
            <button type="button" className="fm-button fm-button--secondary" onClick={() => add("energies")}
              data-testid="wizard-preset-oracle-energies-btn">
              <Plus size={14} aria-hidden="true" /> Energie z MuMax3
            </button>
          </>
        )}
        <button ref={addButton} type="button" className="fm-button fm-button--secondary" onClick={() => add()}
          data-testid="wizard-add-criterion-btn">
          <Plus size={14} aria-hidden="true" /> Dodaj kryterium
        </button>
      </div>
      {notice && <p className="tl-plan-help" role="status">{notice}</p>}
      {undo && undo.after === rows && (
        <div className="tl-plan-line" role="status">
          Usunięto kryterium.
          <button type="button" className="fm-button fm-button--ghost" onClick={() => {
            focusRow.current = undo.index;
            onChange([...undo.before]);
            setUndo(null);
          }}><RotateCcw size={14} aria-hidden="true" /> Cofnij</button>
        </div>
      )}
      {!rows.length ? (
        <p className="tl-plan-help">Przed zapisem potrzebujesz przynajmniej jednego kryterium liczbowego.</p>
      ) : (
        <div className="tl-criteria-table-wrap">
          <table className="tl-table tl-criteria-table" aria-label="Kryteria liczbowe badania">
            <thead>
              <tr>
                {mx3Mode && <th scope="col">Źródło wzorca</th>}
                <th scope="col">Obserwabla</th>
                <th scope="col">Oczekiwana wartość</th>
                <th scope="col">atol</th>
                <th scope="col">rtol</th>
                <th scope="col">Jednostka</th>
                <th scope="col" aria-label="Akcje" />
              </tr>
            </thead>
            <tbody>
              {rows.map((row, index) => {
                const issue = wizardCriterionIssue(row, sourceKind);
                const bad = invalidField(row, sourceKind);
                const issueId = `wizard-issue-${index}`;
                const suffix = `${translated ? "kroku translacji" : "kryterium"} ${index + 1}`;
                function field(name: ValueField, label: string) {
                  const numeric = name !== "metricKey" && name !== "unit";
                  return (
                    <>
                      <input type="text" aria-label={`${label} ${suffix}`} spellCheck={false} autoComplete="off"
                        ref={name === "metricKey" ? node => {
                          if (node) fields.current.set(index, node);
                          else fields.current.delete(index);
                        } : undefined}
                        data-testid={`wizard-criterion-${name}-${index}`}
                        className={`tl-input tl-input--mono${numeric ? " tl-input--numeric" : ""}`}
                        value={row[name]} aria-invalid={bad === name} aria-describedby={bad === name ? issueId : undefined}
                        onChange={event => update(index, { [name]: numeric ? event.target.value.replace(",", ".") : event.target.value })} />
                      {bad === name && <small id={issueId} className="tl-plan-issue">{issue}</small>}
                    </>
                  );
                }
                return (
                  <tr key={`${row.id}-${row.sourceLine ?? "custom"}-${index}`} data-testid={`wizard-criterion-row-${index}`}>
                    {mx3Mode && (
                      <td data-label="Źródło wzorca">
                        <select aria-label={`Źródło kryterium ${index + 1}`} className="tl-select"
                          value={row.mode ?? "fixed"} data-testid={`wizard-criterion-mode-${index}`}
                          onChange={event => update(index, { mode: event.target.value as WizardCriterionDraft["mode"] })}>
                          <option value="fixed">Stała wartość</option>
                          <option value="oracle_mumax3">MuMax3 Oracle</option>
                        </select>
                      </td>
                    )}
                    <td className="tl-crit-col-field" data-label="Obserwabla">
                      {field("metricKey", "Obserwabla")}
                      {row.sourceLine != null && (
                        <small className={stale ? "tl-plan-manual" : "tl-plan-help"}>
                          {stale ? "Poprzednia translacja" : "reference.mx3"} · L{row.sourceLine} {row.sourceLabel}
                        </small>
                      )}
                    </td>
                    <td className="tl-crit-col-expected" data-label="Wartość oczekiwana">
                      {row.mode === "oracle_mumax3" ? <span className="tl-plan-help">Z MuMax3</span>
                        : field("expectedValue", "Wartość oczekiwana")}
                    </td>
                    <td data-label="atol">{field("atol", "atol")}</td>
                    <td data-label="rtol">{field("rtol", "rtol")}</td>
                    <td data-label="Jednostka">{field("unit", "Jednostka")}</td>
                    <td data-label="Akcje" className="tl-criteria-actions-cell">
                      <button type="button" className="fm-button fm-button--ghost"
                        aria-label={`Usuń kryterium ${row.metricKey || index + 1}`} onClick={() => remove(index)}>
                        <Trash2 size={15} aria-hidden="true" />
                      </button>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      )}
    </fieldset>
  );
}

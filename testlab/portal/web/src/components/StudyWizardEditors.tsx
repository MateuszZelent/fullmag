import { Columns2, RefreshCw, RotateCcw, Wand2 } from "lucide-react";
import { useEffect, useMemo, useState } from "react";
import type { FemAirboxConfig, Mx3TranslateResponse, StudySourceKind } from "@testlab/contracts";

import { usePortalReadOnly } from "../hooks/usePortalReadOnly";
import { testlabApi } from "../api/client";
import { createFemPreviewRequest, mx3ImportSummary, presentFemPreview, watchFemPreview, type FemPreviewResult } from "../model/v3Helpers";
import { FullmagCodeEditor } from "./FullmagCodeEditor";
import { Mx3ExpectReview, Mx3ImportSummary } from "./Mx3ExpectReview";

interface ScriptPair {
  readonly mx3: string;
  readonly python: string;
  readonly onMx3: (value: string) => void;
  readonly onPython: (value: string) => void;
}

interface SourceProps extends ScriptPair {
  readonly kind: StudySourceKind;
  readonly observables: string;
  readonly onObservables: (value: string) => void;
  readonly onReturnToMx3: () => void;
}

export function WizardSourceEditors(props: SourceProps) {
  const [companion, setCompanion] = useState(false);
  const [compare, setCompare] = useState(false);
  const mx3 = props.kind === "mx3";
  const name = mx3 ? "reference.mx3" : "scenario.py";
  const canCompare = !mx3 && (compare || Boolean(props.mx3.trim()));
  const paired = canCompare && compare;
  return (
    <section className="tl-plan-section" aria-label="Pliki badania">
      <div className="tl-plan-line tl-plan-line--spread">
        <div className="tl-segmented" role="group" aria-label="Wybór pliku">
          <button type="button" className="tl-segmented__btn" aria-pressed={!companion}
            onClick={() => setCompanion(false)} data-testid="wizard-main-source-tab">
            {name}
          </button>
          <button type="button" className="tl-segmented__btn" aria-pressed={companion}
            onClick={() => setCompanion(true)} data-testid="wizard-observables-tab">
            observables.py {props.observables.trim() && <span className="tl-plan-dot" role="img" aria-label="Dołączony" />}
          </button>
        </div>
        {canCompare && !companion && (
          <div className="tl-plan-line">
            <button type="button" className="fm-button fm-button--secondary" aria-pressed={paired}
              onClick={() => setCompare(!compare)} data-testid="wizard-step1-compare-mx3-btn">
              <Columns2 size={14} aria-hidden="true" /> {paired ? "Ukryj .mx3" : "Porównaj z .mx3"}
            </button>
            <button type="button" className="fm-button fm-button--ghost"
              onClick={props.onReturnToMx3} data-testid="wizard-return-mx3-btn">
              <Wand2 size={14} aria-hidden="true" /> Wróć do MuMax3
            </button>
          </div>
        )}
      </div>
      {companion ? (
        <>
          <p className="tl-plan-help">Opcjonalny skrypt obliczający obserwable trafi do pakietu, jeśli zawiera kod.</p>
          <FullmagCodeEditor key="observables" id="wiz-code-observables" language="python" fileLabel="observables.py"
            ariaLabel="Skrypt obserwabli (observables.py)" minHeight={245} maxHeight={480} value={props.observables}
            onChange={props.onObservables} testId="wizard-observables-editor" />
        </>
      ) : (
        <>
          {paired && <p className="tl-plan-help">W trybie Python skrypt MuMax3 służy wyłącznie do porównania w kreatorze.</p>}
          <div className={paired ? "tl-split-editor" : "tl-field"} data-testid={paired ? "wizard-step1-split-editor" : undefined}>
            {paired && (
              <FullmagCodeEditor key="reference" id="wiz-step1-mx3-compare" language="mx3" fileLabel="reference.mx3"
                ariaLabel="Zachowany skrypt MuMax3 (reference.mx3)" minHeight={265} maxHeight={480}
                value={props.mx3} onChange={props.onMx3} testId="wizard-step1-mx3-editor" />
            )}
            <FullmagCodeEditor key={name} id="wiz-code-source" language={mx3 ? "mx3" : "python"} fileLabel={name}
              ariaLabel={mx3 ? "Edytor skryptu MuMax3 (reference.mx3)" : "Edytor skryptu Python Fullmag (scenario.py)"}
              minHeight={265} maxHeight={480} value={mx3 ? props.mx3 : props.python}
              onChange={mx3 ? props.onMx3 : props.onPython} testId="wizard-source-editor" />
          </div>
        </>
      )}
    </section>
  );
}

interface TranslationProps extends ScriptPair {
  readonly translation: Mx3TranslateResponse | null;
  readonly stale: boolean;
  readonly translating: boolean;
  readonly airbox: FemAirboxConfig;
  readonly error: string | null;
  readonly draftCount: number;
  readonly editedPython: boolean;
  readonly onTranslate: (replaceScript: boolean) => void;
  readonly onRestore: () => void;
}

export function WizardTranslationEditors(props: TranslationProps) {
  const { translation, stale, translating, python, mx3, airbox } = props;
  const readOnly = usePortalReadOnly();
  const [showFem, setFem] = useState(false);
  const fem = showFem && !readOnly;
  const [result, setResult] = useState<FemPreviewResult | null>(null);
  const request = useMemo(() => fem && translation
    ? createFemPreviewRequest(python, mx3, airbox, translation) : null,
    [fem, python, mx3, airbox, translation]);
  useEffect(() => watchFemPreview(request, testlabApi.renderStudyVariants, setResult), [request]);
  const preview = presentFemPreview(request, result);
  const actions = (
    <div className="tl-plan-line tl-plan-line--spread">
      {props.editedPython ? (
        <span className="tl-plan-help">Ręcznie zmieniono <code>scenario.py</code>. Sprawdź, czy skrypt zwraca wymagane pola.</span>
      ) : !translation && (
        <span className="tl-plan-help">{stale ? "Kod pochodzi z poprzedniej translacji." : "Oczekiwanie na translację skryptu."}</span>
      )}
      <div className="tl-plan-line">
        {props.editedPython && !translation && (
          <button type="button" className="fm-button fm-button--secondary" disabled={readOnly || translating}
            onClick={() => props.onTranslate(false)} data-testid="wizard-refresh-criteria">
            Odśwież tylko kryteria
          </button>
        )}
        <button type="button" className="fm-button fm-button--secondary" disabled={readOnly || translating}
          onClick={() => props.onTranslate(true)} data-testid="wizard-retranslate-btn">
          <RefreshCw size={14} className={translating ? "tl-spin" : undefined} aria-hidden="true" />
          {translating ? "Tłumaczenie…" : "Odśwież translację"}
        </button>
      </div>
    </div>
  );
  return (
    <>
      {translation ? (
        <Mx3ImportSummary translation={translation} draftCount={props.draftCount}>{actions}</Mx3ImportSummary>
      ) : actions}
      {props.error && <div className="tl-alert tl-alert--danger" role="alert">{props.error}</div>}
      {translation && translation.diagnostics.length > 0 && (
        <div className="tl-fidelity-banner tl-fidelity-banner--warn" data-testid="wizard-fidelity-diagnostics">
          <strong>Sprawdź różnice w tłumaczeniu ({translation.diagnostics.length})</strong>
          <ul className="tl-fidelity-list">
            {translation.diagnostics.map((item, index) => (
              <li key={`${item.line}-${index}`}>
                <strong>Linia {item.line} · {item.severity === "unsupported" ? "brak obsługi" : "częściowa obsługa"}</strong>
                {" "}<code>{item.symbol}</code> {item.message}
              </li>
            ))}
          </ul>
        </div>
      )}
      <div className="tl-split-editor">
        <div className="tl-field">
          <div className="tl-plan-line"><span className="tl-plan-label">Oryginał MuMax3</span></div>
          <FullmagCodeEditor id="wiz-tr-mx3" language="mx3" fileLabel="reference.mx3" ariaLabel="Oryginał MuMax3 (reference.mx3)"
            minHeight={315} maxHeight={530} value={mx3} onChange={props.onMx3} testId="wizard-tr-mx3-editor" />
        </div>
        <div className="tl-field">
          <div className="tl-plan-line tl-plan-line--spread">
            <span className="tl-plan-label">{fem ? "Podgląd FEM" : "Skrypt Fullmaga"}</span>
            <div className="tl-segmented" role="group" aria-label="Przełącz wariant FDM i FEM">
              <button type="button" className="tl-segmented__btn" aria-pressed={!fem}
                onClick={() => setFem(false)} data-testid="wizard-tr-fdm-btn">FDM</button>
              <button type="button" className="tl-segmented__btn" aria-pressed={fem} disabled={readOnly || !translation}
                onClick={() => setFem(true)} data-testid="wizard-tr-fem-btn">FEM</button>
            </div>
          </div>
          {fem && !translation ? <p className="tl-plan-wait">Odśwież translację, aby zobaczyć podgląd FEM.</p> : (
            <FullmagCodeEditor key={fem ? "fem" : "fdm"} id="wiz-tr-py" language="python"
              fileLabel={fem ? "variants/fem.py" : "scenario.py"} statusBadge={fem ? preview.badge : stale ? "Nieaktualny" : null}
              readOnly={fem} ariaLabel={fem ? "Wygenerowany skrypt Fullmag FEM" : "Wygenerowany skrypt Fullmag (scenario.py)"}
              minHeight={315} maxHeight={530} value={fem ? preview.text : python}
              onChange={fem ? undefined : props.onPython} testId={fem ? "wizard-tr-fem-editor" : "wizard-tr-py-editor"} />
          )}
        </div>
      </div>
      {translation && translation.extracted_expects.length > 0 && (
        <div className="tl-fieldset" data-testid="wizard-extracted-expects">
          <div className="tl-plan-line tl-plan-line--spread">
            <strong className="tl-plan-label">
              Oczekiwania z <code>reference.mx3</code> ({translation.extracted_expects.length})
            </strong>
            {mx3ImportSummary(translation).eligible > 0 && (
              <button type="button" className="fm-button fm-button--secondary" onClick={props.onRestore} disabled={readOnly || translating}>
                <RotateCcw size={14} aria-hidden="true" /> Przywróć kryteria z .mx3
              </button>
            )}
          </div>
          <Mx3ExpectReview expects={translation.extracted_expects} />
        </div>
      )}
    </>
  );
}

import type { ReactNode } from "react";
import type { Mx3ExpectExpression, Mx3TranslateResponse } from "@testlab/contracts";
import { mx3ComparisonIssue, mx3ImportSummary } from "../model/v3Helpers";

export function Mx3ImportSummary({ translation, draftCount, savedCount, children }: {
  translation: Mx3TranslateResponse;
  draftCount: number;
  savedCount?: number;
  children?: ReactNode;
}) {
  const info = mx3ImportSummary(translation);
  return (
    <div className={`tl-alert tl-plan-line tl-plan-line--spread ${info.needsReview ? "tl-alert--warn" : "tl-alert--info"}`}
      data-testid="mx3-import-summary">
      <div role="status">
        <div className="tl-plan-line">
          <strong>{info.needsReview ? "Sprawdź analizę .mx3" : "Analiza .mx3"}</strong>
          <span>{translation.translator_source === "fullmag_importer" ? "Importer Fullmaga" : "Analizator statyczny"}</span>
          {translation.detected_grid && <span>Siatka · {translation.detected_grid.join(" × ")}</span>}
          {info.staticProbes > 0 && <span>Odczyty statyczne · {info.staticProbes}</span>}
          {(!info.staticProbes || info.otherStages > 0) && (
            <span>{info.staticProbes ? "Pozostałe etapy" : "Etapy"} · {info.otherStages}</span>
          )}
        </div>
        <div className="tl-plan-line">
          <strong data-testid="def-extracted-expects-pill">
            {info.total ? `Porównywalne kryteria · ${info.eligible} z ${info.total}` : "Brak wyrażeń expect"}
          </strong>
          {info.skipped > 0 && <strong>Bez mapowania · {info.skipped}</strong>}
          <span>Kryteria w szkicu · {draftCount}</span>
          {savedCount !== undefined && <span>W zapisanej wersji · {savedCount}</span>}
        </div>
        <p className="tl-plan-help">Werdykt wymaga uruchomienia badania z zapisanymi kryteriami.</p>
      </div>
      {children}
    </div>
  );
}

export function Mx3ExpectReview({ expects }: { expects: readonly Mx3ExpectExpression[] }) {
  const list = (
    <ul className="tl-fidelity-list tl-mx3-expects" aria-label="Oczekiwania wykryte w reference.mx3">
      {expects.map((ex, index) => {
        const issue = mx3ComparisonIssue(ex);
        return (
          <li key={`${ex.line}-${index}`}>
            <strong>Linia {ex.line} · {ex.label}</strong>{" "}
            <code>{ex.actual_expr}</code>{!issue && ex.observable_key && ex.observable_key !== ex.label
              ? <> → <code>{ex.observable_key}</code></> : null}
            {" = "}{ex.expected_value ?? "?"} ± {ex.tolerance ?? "?"} {ex.unit}
            {issue && <span className="tl-mx3-expects__issue">Bez automatycznego kryterium · {issue}</span>}
          </li>
        );
      })}
    </ul>
  );
  if (expects.length <= 3 || expects.some(mx3ComparisonIssue)) return list;
  return (
    <details className="tl-plan-details">
      <summary>Wyrażenia i tolerancje ({expects.length})</summary>
      {list}
    </details>
  );
}

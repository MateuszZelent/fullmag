import type { Mx3ExpectExpression } from "@testlab/contracts";
import { mx3ComparisonIssue } from "../model/v3Helpers";

export function Mx3ExpectReview({ expects }: { expects: readonly Mx3ExpectExpression[] }) {
  return (
    <ul className="tl-fidelity-list tl-mx3-expects" aria-label="Oczekiwania wykryte w reference.mx3">
      {expects.map((ex, index) => {
        const issue = mx3ComparisonIssue(ex);
        return (
          <li key={`${ex.line}-${index}`}>
            <strong>Linia {ex.line} · {ex.label}</strong>{" "}
            <code>{ex.actual_expr}</code>{ex.observable_key ? <> → <code>{ex.observable_key}</code></> : null}
            {" = "}{ex.expected_value ?? "?"} ± {ex.tolerance ?? "?"} {ex.unit}
            {issue && <span className="tl-mx3-expects__issue">Wymaga sprawdzenia · {issue}</span>}
          </li>
        );
      })}
    </ul>
  );
}

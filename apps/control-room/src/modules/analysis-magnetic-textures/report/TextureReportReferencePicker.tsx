"use client";

import type { MultiRunSweepComparisonRow } from "../magneticTexturesTypes";

/** Restrict comparison to distinct results qualified against the selected primary run. */
export function eligibleTextureReportReferences(
  rows: readonly MultiRunSweepComparisonRow[], primaryId: string | null,
): readonly MultiRunSweepComparisonRow[] {
  if (!primaryId || !rows.some(row => row.resultId === primaryId && row.comparisonEligible)) return [];
  const seen = new Set<string>();
  return rows.filter(row => {
    if (!row.comparisonEligible || !row.resultId || row.resultId === primaryId || seen.has(row.resultId)) return false;
    seen.add(row.resultId);
    return true;
  });
}

export function TextureReportReferencePicker({rows, selectedId, onChange}: {
  rows: readonly MultiRunSweepComparisonRow[];
  selectedId: string | null;
  onChange: (id: string | null) => void;
}) {
  return <div>
    <label>Reference run for presentation
      <select className="fm-magtex-select" value={selectedId ?? ""} disabled={!rows.length}
        onChange={event => {
          const id = event.target.value;
          onChange(id && rows.some(row => row.resultId === id) ? id : null);
        }}>
        <option value="">No reference run</option>
        {rows.map(row => <option key={row.resultId} value={row.resultId ?? ""}>
          {row.label} · {row.parameterName} {row.parameterValue ?? "—"} {row.parameterUnit}
        </option>)}
      </select>
    </label>
    <p className="fm-magtex-card__subtitle">
      {rows.length ? "Only completed, comparable runs are available." : "No comparable reference run is available for this result."}
    </p>
  </div>;
}

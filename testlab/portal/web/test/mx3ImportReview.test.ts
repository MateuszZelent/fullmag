import assert from "node:assert/strict";
import { test } from "node:test";

import * as mx3 from "../src/model/v3Helpers.ts";
import * as draft from "../src/model/studyDefinitionDraft.ts";

const reading = {
  line: 12, label: "kxx", actual_expr: "B_demag.Average()[0]",
  observable_key: "kxx", expected_value: -1 / 3, tolerance: 5e-4, unit: "T",
};
const translation = {
  stages_detected: 4, static_probes_detected: 3, diagnostics: [], fidelity_status: "verified" as const,
  extracted_expects: [reading, { ...reading, label: "other", comparison_issue: "Brak pola." }],
};

test("the nine existing cube references survive repeated imports without duplicate comparisons", () => {
  const axes = ["x", "y", "z"];
  const inputs = axes.flatMap((m, axis) => axes.map((component, index) => {
    const key = "k" + m + component;
    return { ...reading, label: key, observable_key: key, actual_expr: "B_demag.Average()[" + index + "]",
      line: 16 + 5 * axis + index, expected_value: axis === index ? -1 / 3 : 0 };
  }));
  const saved = mx3.buildNumericAssertionsFromMx3Expects(inputs, "s3").map((item, index) => {
    const { source_line, ...entry } = item;
    return { ...entry, assertion_id: "a_" + (index + 1) + "_" + item.actual.field,
      reference: { ...item.reference, sha256: "1".repeat(64) }, description: "MuMax3 expect('" + item.actual.field + "')" };
  });
  const incoming = mx3.buildNumericAssertionsFromMx3Expects(inputs, "s1");
  const before = draft.toEditableRows(saved);
  const numericRows = saved.map(row => draft.createEditableAssertionRow(row));
  assert.deepEqual(draft.refreshDefinitionCriteria(numericRows, "s1", incoming), numericRows);
  const once = draft.refreshDefinitionCriteria(before, "s1", incoming);
  const twice = draft.refreshDefinitionCriteria(once, "s1", incoming);
  assert.deepEqual(twice, before);
  assert.deepEqual(draft.buildAssertionsFromEditable(twice), saved);
  for (const change of [{ expectedValue: "0" }, { unit: "A/m" }, { atol: "1e-4" }, { rtol: "1e-6" },
    { artifact: "other.json" }, { field: "another" }]) {
    const different = [{ ...before[0]!, ...change }, ...before.slice(1)];
    assert.equal(draft.refreshDefinitionCriteria(different, "s1", incoming).length, 10);
  }
});

test("a repeat import of the same expression retains the saved reference and norm", () => {
  const incoming = mx3.buildNumericAssertionsFromMx3Expects([reading], "solve");
  const saved = {
    ...incoming[0]!, norm: "linf" as const,
    reference: { field: "reference_kxx", sha256: "a".repeat(64), source: "fixture" },
  };
  const current = draft.toEditableRows([saved]);
  const stale = draft.applyMx3SourceEditToCriteria(current, "updated", "original");
  assert.equal(stale[0]!.staleFromMx3, true);
  const next = draft.refreshDefinitionCriteria(stale, "solve", incoming);
  assert.equal(next[0]!.staleFromMx3, false);
  assert.deepEqual(draft.replacedMx3Criteria([{ ...current[0]!, atol: 5e-4, rtol: 0 }], next), []);
  assert.deepEqual(draft.buildAssertionsFromEditable(next), [saved]);
  assert.deepEqual(draft.replacedMx3Criteria(current, next), []);
});

test("replacing a pinned expected value warns before dropping its reference", () => {
  const incoming = mx3.buildNumericAssertionsFromMx3Expects([reading], "solve");
  const current = draft.toEditableRows([{
    ...incoming[0]!, reference: { field: "reference_kxx", sha256: "a".repeat(64), source: "fixture" },
  }]);
  const changed = mx3.buildNumericAssertionsFromMx3Expects([{ ...reading, expected_value: 0 }], "solve");
  const next = draft.refreshDefinitionCriteria(current, "solve", changed);
  assert.deepEqual(draft.replacedMx3Criteria(current, next), [current[0]!.assertion_id]);
  assert.deepEqual(draft.buildAssertionsFromEditable(next), changed);
});

test("detected expressions and probe stages are distinct from eligible criteria", () => {
  const review = mx3.mx3ImportSummary(translation);
  assert.deepEqual(review, { total: 2, eligible: 1, skipped: 1, staticProbes: 3, otherStages: 1, needsReview: true });
  const clean = { ...translation, extracted_expects: [reading], static_probes_detected: undefined };
  assert.deepEqual(mx3.mx3ImportSummary(clean),
    { total: 1, eligible: 1, skipped: 0, staticProbes: 0, otherStages: 4, needsReview: false });
  assert.equal(mx3.mx3ImportSummary({ ...clean, fidelity_status: "warning" }).needsReview, true);
  assert.equal(mx3.mx3ImportSummary({ ...clean, diagnostics: [
    { line: 1, construct: "function", symbol: "probe", message: "Brak pola.", severity: "unsupported" },
  ] }).needsReview, true);
  assert.equal(mx3.mx3ImportSummary({ ...clean, extracted_expects: [{ ...reading, tolerance: null }] }).needsReview, true);
});

test("an interpreter failure cannot replace the user's script with a non-runnable stub", () => {
  const invalid = {
    study_py: '"""import"""\nraise SystemExit("not runnable")',
    diagnostics: [{ line: 16, construct: "parse_or_interpret", severity: "unsupported" as const,
      message: "line 16: Vector index out of range: 4" }],
  };
  assert.equal(mx3.mx3ImportFailure(invalid), "Linia 16 · Indeks 4 jest poza zakresem. Wybierz składową 0, 1 lub 2.");
  assert.ok(mx3.mx3ImportFailure({ study_py: "", diagnostics: [] }));
  assert.equal(mx3.mx3ImportFailure({ study_py: "study = fm.study()", diagnostics: [] }), null);
});

test("replacing a saved hook requires confirmation even if the script was never marked dirty", () => {
  const generated = "study = fm.study()\n";
  const custom = generated + "def compute_observables(results):\n    return {'kxx': 0}\n";
  assert.equal(mx3.mx3ScriptConflict(custom, generated), true);
  assert.equal(mx3.mx3ScriptConflict(generated, generated), false);
  assert.equal(mx3.mx3ScriptConflict("  ", generated), false);
});

test("an existing criterion can lose data even if its identity survived the translation", () => {
  const imported = mx3.buildNumericAssertionsFromMx3Expects([reading], "solve");
  const [current] = draft.toEditableRows(imported);
  const next = draft.refreshDefinitionCriteria([current!], "solve",
    mx3.buildNumericAssertionsFromMx3Expects([{ ...reading, expected_value: 0.1 }], "solve"));
  assert.equal(next[0]!.rowKey, current!.rowKey);
  assert.deepEqual(draft.replacedMx3Criteria([current!], next), [current!.assertion_id]);
  assert.deepEqual(draft.replacedMx3Criteria([current!], []), [current!.assertion_id]);
  assert.deepEqual(draft.replacedMx3Criteria([current!], [{ ...current!, sourceLine: "25" }]), []);
});

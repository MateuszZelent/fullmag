import assert from "node:assert/strict";
import { test } from "node:test";

import { buildNumericAssertionsFromMx3Expects } from "../src/model/v3Helpers.ts";
import {
  buildAssertionsFromEditable,
  definitionAssertionsForVersion,
  retainedDefinitionRows,
  toEditableRows,
} from "../src/model/studyDefinitionDraft.ts";

const solver = { kind: "solver.completed" as const, step_id: "s1", assertion_id: "solver_ok" };
const [imported] = buildNumericAssertionsFromMx3Expects([{
  line: 12, label: "mx", actual_expr: "m.average()[0]",
  observable_key: "mx_final", expected_value: 0.125, tolerance: 1e-5, unit: "1",
}], "s1");
const raw = { ...imported!, norm: "linf" as const, reference: { field: "reference_mx", sha256: "f".repeat(64), source: "fixture" } };

test("the variants version receives the exact definition draft, including deliberate deletion", () => {
  const criteria = [solver, raw];
  const draft = { versionId: "a@1", assertionRows: toEditableRows(criteria), assertionsDirty: true };
  assert.deepEqual(definitionAssertionsForVersion("a@1", [solver], draft), criteria);
  assert.deepEqual(definitionAssertionsForVersion("b@1", [solver], draft), [solver]);
  assert.deepEqual(definitionAssertionsForVersion("a@1", criteria, { ...draft, assertionRows: [] }), []);
  assert.deepEqual(definitionAssertionsForVersion("a@1", criteria, null), criteria);
});

test("incomplete edits survive tab switching and block both new version paths", () => {
  const [row] = toEditableRows([imported!]);
  for (const patch of [{ expectedValue: "" }, { expectedValue: "nan" }, { atol: "" }, { rtol: "-1" }, { field: "" }]) {
    const rows = [{ ...row!, ...patch }];
    assert.throws(() => buildAssertionsFromEditable(rows), /Kryterium 1/);
    assert.throws(() => definitionAssertionsForVersion("a@1", [solver], {
      versionId: "a@1", assertionRows: rows, assertionsDirty: true,
    }), /Kryterium 1/);
  }
  const [namedReference] = toEditableRows([raw]);
  assert.throws(() => buildAssertionsFromEditable([{
    ...namedReference!, expectedValue: "", referenceSha256: "",
  }]), /Kryterium 1/);
  const pinnedOnly = { ...raw, expected_value: undefined };
  assert.deepEqual(buildAssertionsFromEditable(toEditableRows([pinnedOnly]))[0]?.reference, raw.reference);
});

test("replacing auto-imported criteria preserves manual collisions and unrelated steps", () => {
  const manual = { ...imported!, source_line: 20, description: "Independent check", assertion_id: "mx_final" };
  const elsewhere = { ...imported!, step_id: "s2", assertion_id: "second_step" };
  const rows = toEditableRows([manual, solver, elsewhere, imported!]);
  const keep = retainedDefinitionRows(rows, "s1");
  assert.deepEqual(keep.map(row => row.raw), [manual, solver, elsewhere]);
  const replaced = buildNumericAssertionsFromMx3Expects([{
    label: "mx", actual_expr: "m.average()[0]", observable_key: "mx_final",
    line: 12, expected_value: -1, tolerance: 0, unit: "1",
  }], "s1", keep.map(row => row.assertion_id));
  assert.equal(replaced[0]?.assertion_id, "mx_final_l12");
});

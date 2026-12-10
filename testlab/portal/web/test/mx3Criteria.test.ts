import assert from "node:assert/strict";
import { test } from "node:test";

import { analyzeMx3Source } from "../../orchestration/src/study-codegen.ts";
import * as criteria from "../src/model/v3Helpers.ts";

const finalMx = {
  label: "mx",
  actual_expr: "m.average()[0]",
  line: 8,
  observable_key: "mx_final",
  expected_value: 0,
  tolerance: 0,
  unit: "1",
};

test("only mapped, comparable observations with explicit finite values enter a manifest", () => {
  const detected = [
    { ...finalMx, line: 2, comparison_issue: "Odczyt przed ostatnim etapem." },
    { ...finalMx, line: 3, expected_value: null },
    { ...finalMx, line: 4, tolerance: null },
    { ...finalMx, line: 5, observable_key: undefined },
    { ...finalMx, line: 6, tolerance: -1 },
    { ...finalMx, line: 7, expected_value: Infinity },
    finalMx,
  ];
  const assertions = criteria.buildNumericAssertionsFromMx3Expects(detected, "solve");
  const editable = criteria.mx3ExpectsToWizardCriteria(detected);
  assert.deepEqual(assertions.map(r => [r.source_line, r.expected_value, r.atol]), [[8, 0, 0]]);
  assert.deepEqual(criteria.buildNumericAssertionsFromWizardCriteria(editable, "solve"), assertions);
  assert.deepEqual(detected.map(criteria.mx3ComparisonIssue).map(Boolean),
    [true, true, true, true, true, true, false]);
  assert.equal(criteria.mx3ComparisonIssue(detected[0]!), detected[0]!.comparison_issue);
});

test("incomplete or negative manual values identify their row before save", () => {
  const row = { id: "manual", metricKey: "mx_final", expectedValue: "0", atol: "0", rtol: "0", unit: "1" };
  for (const patch of [
    { metricKey: " " }, { expectedValue: "" }, { expectedValue: "NaN" }, { atol: "-1" },
    { atol: " " }, { rtol: "" }, { rtol: "Infinity" }, { unit: "" },
  ]) {
    assert.throws(() => criteria.buildNumericAssertionsFromWizardCriteria([row, { ...row, ...patch }], "solve"), /2/);
  }
  assert.equal(criteria.buildNumericAssertionsFromWizardCriteria([row], "solve")[0]!.expected_value, 0);
});

test("retranslation removes deleted source criteria and preserves independent manual criteria", () => {
  const manual = { id: "custom", metricKey: "custom", expectedValue: "3", atol: "1e-4", rtol: "0", unit: "J" };
  const existing = [manual, ...criteria.mx3ExpectsToWizardCriteria([finalMx])];
  assert.deepEqual(criteria.replaceWizardMx3Criteria(existing, []), [manual]);
  assert.deepEqual(criteria.replaceWizardMx3Criteria(existing, [{ ...finalMx, comparison_issue: "Etap." }]), [manual]);
  assert.deepEqual(criteria.replaceWizardMx3Criteria(existing, [finalMx]), existing);
});

test("a delayed translation cannot complete after the source changed, even when selected again", async () => {
  const scope = criteria.createMx3TranslationScope();
  let resolve!: (value: string) => void;
  const replies: string[] = [];
  const first = scope.begin();
  const old = new Promise<string>(r => { resolve = r; }).then(v => { if (first()) replies.push(v); });
  scope.invalidate();
  const second = scope.begin();
  assert.ok(second());
  resolve("study A");
  await old;
  assert.deepEqual(replies, []);
  const third = scope.begin();
  assert.equal(second(), false);
  assert.equal(third(), true);
});


test("source to editable criteria keeps the earlier stage for review and commits only the final observation", () => {
  const { extracted_expects: observations } = analyzeMx3Source([
    "Run(1e-9)",
    'expect("early", m.comp(0).average(), 0.1, 0.01)',
    "Run(1e-9)",
    'expect("final", m.comp(0).average(), 0.3, 0.01)',
  ].join("\n"));
  assert.deepEqual(observations.map(row => row.label), ["early", "final"]);
  assert.match(criteria.mx3ComparisonIssue(observations[0]!) ?? "", /sprzed ostatniego etapu/);
  const rows = criteria.replaceWizardMx3Criteria([], observations);
  const saved = criteria.buildNumericAssertionsFromWizardCriteria(rows, "solve");
  assert.deepEqual(saved.map(item => [item.actual.field, item.expected_value, item.source_line]), [["mx_final", 0.3, 4]]);
});

test("omitted physics keeps the detected observation visible but saves only manual criteria", () => {
  const { extracted_expects: observations } = analyzeMx3Source([
    "SetPBC(1,0,0)",
    "Relax()",
    'expect("my", m.average()[1], 0, 0.001)',
  ].join("\n"));
  const manual = { id: "m", metricKey: "mx_final", expectedValue: "1", atol: "0", rtol: "0", unit: "1" };
  assert.deepEqual(observations.map(row => row.label), ["my"]);
  assert.deepEqual(criteria.buildNumericAssertionsFromMx3Expects(observations, "solve"), []);
  assert.deepEqual(criteria.replaceWizardMx3Criteria([manual], observations), [manual]);
  assert.match(criteria.mx3ComparisonIssue(observations[0]!) ?? "", /SetPBC/);
});

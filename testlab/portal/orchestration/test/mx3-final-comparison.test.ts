import assert from "node:assert/strict";
import test from "node:test";

import { analyzeMx3Source } from "../dist/index.js";

test("MuMax3 earlier observations stay visible without becoming final-state criteria", () => {
  const result = analyzeMx3Source(`
Run(1e-9)
expect("early", m.comp(0).average(), 0.1, 0.01)
earlier := m.average()
Run(1e-9)
expect("saved", earlier[0], 0.2, 0.01)
expect("final", m.comp(0).average(), 0.3, 0.01)
`);
  assert.deepEqual(result.extracted_expects.map((item) => item.label), ["early", "saved", "final"]);
  const [early, saved, final] = result.extracted_expects;
  assert.match(early!.comparison_issue ?? "", /sprzed ostatniego etapu/);
  assert.match(saved!.comparison_issue ?? "", /sprzed ostatniego etapu/);
  assert.equal(final!.comparison_issue, undefined);
  assert.equal(final!.observable_key, "mx_final");
});

test("MuMax3 observations outside an explicit translated endpoint require review", () => {
  const initialOnly = analyzeMx3Source('expect("initial", m.comp(0).average(), 1, 0.01)');
  assert.match(initialOnly.extracted_expects[0]!.comparison_issue ?? "", /nie wykonuje etapu/);
  const changedAfterRun = analyzeMx3Source(`
Run(1e-9)
expect("final", m.comp(0).average(), 0.3, 0.01)
m = uniform(0, 1, 0)
expect("after-reset", m.comp(0).average(), 0, 0.01)
`);
  assert.equal(changedAfterRun.extracted_expects[0]!.comparison_issue, undefined);
  assert.match(changedAfterRun.extracted_expects[1]!.comparison_issue ?? "", /po zmianie stanu/);
});

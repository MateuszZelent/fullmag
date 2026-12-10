import assert from "node:assert/strict";
import test from "node:test";

import { analyzeMx3Source } from "../dist/index.js";

test("MuMax3 expectation labels do not change the measured quantity or units", () => {
  const { extracted_expects: items } = analyzeMx3Source([
    "Run(1e-9)",
    'expect("mx", E_total.Get(), 2e-18, 1e-20)',
    'expectv("m", B_ext.Average(), vector(0,0,1e-3), 1e-6)',
    'expect("energy_ratio_R", 2+3, 5, 0.1)',
  ].join("\n"));
  assert.equal(items[0]!.observable_key, "e_total_final");
  assert.equal(items[0]!.unit, "J");
  assert.equal(items[0]!.comparison_issue, undefined);
  for (const field of items.slice(1, 4)) {
    assert.equal(field.unit, "T");
    assert.ok(field.comparison_issue);
  }
  assert.ok(items[4]!.comparison_issue);
});

test("MuMax3 exchange with active or unknown DMI requires a composite comparison", () => {
  for (const source of ["Dind=1e-3", "Dbulk=-2e-3", "Dind=abs(1e-3)", "Dind.SetRegion(1, 1e-3)"]) {
    const { extracted_expects, study_py } = analyzeMx3Source(source + '\nRun(1e-9)\nexpect("E", E_exch.Get(), 0, 1e-22)');
    assert.match(extracted_expects[0]!.comparison_issue ?? "", /DMI/);
    assert.doesNotMatch(study_py, /study\.save\("E_ex",/);
  }
  const { extracted_expects } = analyzeMx3Source('Dind=0\nRun(1e-9)\nexpect("E", E_exch.Get(), 0, 1e-22)');
  assert.equal(extracted_expects[0]!.observable_key, "e_ex_final");
  assert.equal(extracted_expects[0]!.comparison_issue, undefined);
});

test("MuMax3 aliases retain the original sample, while variable reassignment replaces prior values", () => {
  const { extracted_expects: results } = analyzeMx3Source([
    "tol := 1e-3", "target := vector(1,2,3)", "old := m.average()", "saved := old",
    "Run(1e-9)", "old = B_ext.average()", "tol = 2*tol", "newtol := tol",
    "tol = abs(1e-8)", "target = m.average()",
    'expect("saved",saved[1],1,newtol)', 'expect("new",old[1],1,tol)',
    'expectv("target",m.average(),target,newtol)',
  ].join("\n"));
  assert.match(results[0]!.comparison_issue ?? "", /sprzed ostatniego etapu/);
  assert.equal(results[0]!.observable_key, "my_final");
  assert.equal(results[0]!.tolerance, 2e-3);
  assert.ok(results[1]!.comparison_issue);
  assert.equal(results[1]!.tolerance, null);
  assert.deepEqual(results.slice(2).map((item) => item.expected_value), [null, null, null]);
});

test("MuMax3 fixed steps belong to the run that consumed them and an adaptive RK4 reset is explicit", () => {
  const result = analyzeMx3Source([
    "SetSolver(4)", "FixDt=2e-15", "Run(1e-12)", "FixDt=4e-15", "Run(1e-12)",
    "FixDt=0", "Run(2e-12)", 'expect("x",m.average()[0],1,1e-3)',
  ].join("\n"));
  const actions = result.study_py.split("\n").filter((line) => /study\.solver|study\.stages\.add_run|^raise /.test(line));
  const stage = (n: number) => actions.findIndex((line) => line.includes('stage_id="stage_' + n + '"'));
  const step = (dt: number) => actions.findIndex((line) => {
    const found = line.match(/fix_dt=([0-9.e+-]+)/);
    return found && Number(found[1]) === dt;
  });
  assert.ok(step(2e-15) >= 0 && step(2e-15) < stage(1));
  assert.ok(stage(1) < step(4e-15) && step(4e-15) < stage(2));
  assert.ok(result.diagnostics.some((d) => d.construct === "unsupported_adaptive_rk4"));
  assert.ok(result.extracted_expects[0]!.comparison_issue);
  assert.ok(actions.slice(stage(2) + 1, stage(3)).some((line) => /^raise /.test(line)));
});

test("MuMax3 arithmetic updates and live quantity handles use the value observed by Expect", () => {
  const result = analyzeMx3Source([
    "count := 4", "count += 1", "count -= 2", "count++", "count--",
    "e := E_total", "Run(1e-9)",
    'expect("energy", e.Get(), count, 0.1)',
    'expect("invalid-index", m[0], count, 0.1)',
  ].join("\n"));
  const [energy, badIndex] = result.extracted_expects;
  assert.equal(energy!.observable_key, "e_total_final");
  assert.equal(energy!.expected_value, 3);
  assert.equal(energy!.comparison_issue, undefined);
  assert.ok(badIndex!.comparison_issue);
});

test("an explicitly selected MuMax3 RK4 starts with adaptive stepping until FixDt is assigned", () => {
  const result = analyzeMx3Source("SetSolver(4)\nRun(1e-9)\nFixDt=2e-15\nRun(1e-9)\nexpect(\"m\",m.average()[0],1,0.1)");
  assert.ok(result.diagnostics.some((d) => d.construct === "unsupported_adaptive_rk4" && d.line === 2));
  assert.ok(result.extracted_expects[0]!.comparison_issue);
});

import assert from "node:assert/strict";
import test from "node:test";

import { parseExpectOutputs, parseMumax3TableTxt } from "../dist/index.js";

test("MuMax3 expectation output keeps named checks separate from physical final channels", () => {
  const oracle = parseExpectOutputs([
    "//mx : 2e-18 OK",
    "//mx_final : 229 OK",
    "//Relative energy non-conservation: : 0.01 OK",
    "//Relative energy non-conservation: : have: +Inf want: -2.0 ± 0.1",
    "//<m>[0] : 0.3 OK",
    "//expect dE0/dE1 : 5e-7 (want 0 +/- 1e-6): OK",
  ].join("\n"));
  assert.equal(oracle.checks.length, 6);
  assert.equal(oracle.checks[2]!.label, "MuMax3 expect(Relative energy non-conservation:)");
  assert.equal(oracle.checks[3]!.observed, "+Inf");
  assert.equal(oracle.checks[3]!.passed, false);
  assert.equal(oracle.observables.mx_final, undefined);
  assert.equal(oracle.observables.mx, undefined);
  assert.equal(oracle.observables["expect:mx"], 2e-18);
  assert.equal(oracle.observables["expect:mx_final"], 229);
  assert.equal(oracle.observables["expect:<m>[0]"], 0.3);
  assert.equal(oracle.observables.dE0_dE1, 5e-7);
});

test("MuMax3 table distinguishes inclusive exchange from pure exchange and carries anisotropy in joules", () => {
  const table = "# t (s)\tE_exch (J)\tE_anis (J)\n1e-9\t3e-18\t2e-18";
  for (const source of [undefined, "Dind=1e-3", "Dbulk.SetRegion(1,1e-3)", "ext_InterDind(0,1,1e-3)"]) {
    const data = parseMumax3TableTxt(table, source);
    assert.deepEqual(data?.channels.e_exch?.values, [3e-18]);
    assert.equal(data?.channels.e_ex, undefined);
    assert.deepEqual(data?.channels.e_ani, { unit: "J", values: [2e-18] });
  }
  assert.deepEqual(parseMumax3TableTxt(table, "Run(1e-9)")?.channels.e_ex?.values, [3e-18]);
});

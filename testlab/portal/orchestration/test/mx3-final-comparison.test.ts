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

test("omitted MuMax3 periodic boundaries retain the expectation but block comparison", () => {
  const script = (pbc: string) => analyzeMx3Source(`
SetGridsize(8,8,1)
SetCellsize(2e-9,2e-9,2e-9)
${pbc}
m = uniform(1,0,0)
Relax()
expect("my", m.average()[1], 0, 1e-3)
`);
  for (const pbc of ["SetPBC(1,0,0)", "SetPBC(images(),0,0)", "print(1); setpbc(1,0,0)"]) {
    const result = script(pbc);
    assert.equal(result.fidelity_status, "warning", pbc);
    assert.ok(result.diagnostics.some((item) => item.symbol === "SetPBC" && item.line === 4), pbc);
    const [criterion] = result.extracted_expects;
    assert.equal(criterion?.label, "my");
    assert.equal(criterion?.observable_key, "my_final");
    assert.equal(criterion?.expected_value, 0);
    assert.match(criterion?.comparison_issue ?? "", /SetPBC/);
  }
  for (const pbc of ["SetPBC(0,0,0)", '// SetPBC(1,0,0)', 'print("text; SetPBC(1,0,0)")']) {
    const result = script(pbc);
    assert.equal(result.fidelity_status, "verified", pbc);
    assert.equal(result.extracted_expects[0]?.comparison_issue, undefined, pbc);
  }
});

test("omitted MuMax3 combined mesh blocks comparison even with zero periodic replicas", () => {
  const script = (mesh: string) => analyzeMx3Source(`
${mesh}
m = uniform(1,0,0)
Relax()
expect("my", m.average()[1], 0, 1e-3)
`);
  for (const mesh of [
    "SetMesh(8,8,1,2e-9,2e-9,2e-9,0,0,0)",
    "print(1); setmesh(8,8,1,2e-9,2e-9,2e-9,1,0,0)",
  ]) {
    const result = script(mesh);
    assert.equal(result.fidelity_status, "warning", mesh);
    assert.ok(result.diagnostics.some((item) => item.symbol === "SetMesh" && item.line === 2), mesh);
    const [criterion] = result.extracted_expects;
    assert.equal(criterion?.label, "my");
    assert.equal(criterion?.expected_value, 0);
    assert.match(criterion?.comparison_issue ?? "", /SetMesh/);
  }
  for (const text of ['// SetMesh(8,8,1,2e-9,2e-9,2e-9,0,0,0)', 'print("text; SetMesh(1,1,1,1,1,1,0,0,0)")']) {
    const result = script(text);
    assert.equal(result.fidelity_status, "verified", text);
    assert.equal(result.extracted_expects[0]?.comparison_issue, undefined, text);
  }
});

test("omitted MuMax3 custom fields and energy cannot validate final magnetization", () => {
  const result = analyzeMx3Source(`
Msat = 1100e3
K := 0.5e6
u := Normalized(ConstVector(1000,0,0))
prefactor := Const((2*K)/Msat.Average())
MyAnis := Mul(prefactor,Mul(Dot(u,m),u))
AddFieldTerm(MyAnis)
AddEdensTerm(Mul(Const(-0.5),Dot(MyAnis,M_full)))
B_ext = vector(0,0,0)
Relax()
B_ext = vector(0,0.3,0)
Relax()
expect("my", m.average()[1], 0.331, 1e-3)
`);
  for (const symbol of ["AddFieldTerm", "AddEdensTerm"]) {
    assert.ok(result.diagnostics.some((item) => item.symbol === symbol && item.severity === "unsupported"), symbol);
  }
  assert.equal(result.extracted_expects[0]?.expected_value, 0.331);
  assert.match(result.extracted_expects[0]?.comparison_issue ?? "", /AddFieldTerm/);
});

test("omitted shape and cubic anisotropy also block automatic comparison", () => {
  for (const [command, symbol] of [
    ["SetGeom(circle(1e-8))", "SetGeom"],
    ["Kc1 = 2e5", "Kc1"],
  ] as const) {
    const result = analyzeMx3Source(`
${command}
Relax()
expect("my", m.average()[1], 0, 1e-3)
`);
    assert.equal(result.fidelity_status, "warning", command);
    assert.match(result.extracted_expects[0]?.comparison_issue ?? "", new RegExp(symbol));
  }
  const supported = analyzeMx3Source(`
Kc1 = 0
Relax()
B_ext = vector(0,0.3,0)
Relax()
expect("my", m.average()[1], 0.331, 1e-3)
`);
  assert.equal(supported.extracted_expects[0]?.comparison_issue, undefined);
});

function finalMagnetizationAfter(setup: string) {
  return analyzeMx3Source(`${setup}\nRelax()\nexpect("my", m.average()[1], 0, 1e-3)\n`);
}

test("MuMax3 zero boundary and anisotropy proofs do not use stale variables", () => {
  const cases = [
    ["images := 0\nimages = 1; SetPBC(images,0,0)", "SetPBC"],
    ["SetPBC(1-(1/2)*2,0,0)", "SetPBC"],
    ["images := 0\nif 1 < 2 { images = 1 }\nSetPBC(images,0,0)", "SetPBC"],
    ["anis := 0\nanis = 2e5; Kc1 = anis", "Kc1"],
    ["Kc1.Set(2e5)", "Kc1"],
  ] as const;
  for (const [setup, symbol] of cases) {
    const result = finalMagnetizationAfter(setup);
    assert.match(result.extracted_expects[0]?.comparison_issue ?? "", new RegExp(symbol), setup);
  }
});

test("MuMax3 command detection respects raw strings and multiline zero PBC", () => {
  const executable = finalMagnetizationAfter('print(`https://test.invalid`); SetPBC(1,0,0)');
  assert.match(executable.extracted_expects[0]?.comparison_issue ?? "", /SetPBC/);
  assert.ok(executable.diagnostics.some((entry) => entry.symbol === "SetPBC" && entry.line === 1));

  const textOnly = finalMagnetizationAfter('print(`notes\nSetPBC(1,0,0)\nRelax()\n`)');
  assert.equal(textOnly.fidelity_status, "verified");
  assert.equal(textOnly.extracted_expects[0]?.comparison_issue, undefined);

  const zeroMultiline = finalMagnetizationAfter("SetPBC(\n  0, 0, 0,\n)");
  assert.equal(zeroMultiline.fidelity_status, "verified");
  assert.equal(zeroMultiline.extracted_expects[0]?.comparison_issue, undefined);
});

test("MuMax3 fallback magnetization, regional fields and open DMI prevent numerical comparison", () => {
  const cases = [
    ["m = Vortex(1, 1)", /m = Vortex/],
    ["SetGridsize(8,8,1)\nmask := newVectorMask(8,8,1)\nmask.SetVector(3,3,0,vector(0,0.3,0))\nB_ext.Add(mask,1)", /B_ext/],
    ["B_ext.SetRegion(0, vector(0, 0.3, 0))", /B_ext/],
    ["Dind = 3e-3\nOpenBC = true", /OpenBC/],
  ] as const;
  for (const [setup, expected] of cases) {
    const result = finalMagnetizationAfter(setup);
    assert.equal(result.extracted_expects[0]?.label, "my");
    assert.match(result.extracted_expects[0]?.comparison_issue ?? "", expected, setup);
  }
  const closed = finalMagnetizationAfter("Dind = 3e-3\nOpenBC = false");
  assert.equal(closed.extracted_expects[0]?.comparison_issue, undefined);
});

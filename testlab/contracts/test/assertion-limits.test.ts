import assert from "node:assert/strict";
import test from "node:test";

import {
  canonicalizeScenarioYaml,
  parseScenarioManifestYaml,
  resolveAssertionLimits,
  resolveCampaignSweep,
  validateScenarioDraftInput,
  type NumericCloseAssertion,
  type ScenarioDraftInput,
} from "../dist/index.js";

const energy = {
  assertion_id: "energy",
  step_id: "solve",
  kind: "numeric.close",
  actual: { artifact: "observables.json", field: "e_total_final" },
  reference: { field: "e_total_final", source: "exact" },
  expected_value: 1e-18,
  norm: "linf",
  unit: "J",
  atol: 0,
  rtol: 0.002,
  discretization_limits: { fem: { rtol: 0.02 } },
};
const sweep = {
  param_name: "nx",
  param_unit: "cells",
  points: [8, 16, 32].map((value) => ({ label: String(value), value })),
};

function draft(assertion: object = energy, defaultSweep: unknown = sweep): ScenarioDraftInput {
  return {
    scenario_id: "limits",
    title: "Limits",
    goal: "Check limits per discretization.",
    mode: "solver_headless",
    target: "fullmag-solver",
    profile: "fullmag-solver-gpu",
    timeout_s: 60,
    default_sweep: defaultSweep as ScenarioDraftInput["default_sweep"],
    steps: [{ step_id: "solve", action: "Solve." }],
    assertions: [
      { assertion_id: "ok", step_id: "solve", kind: "solver.completed" },
      assertion as NumericCloseAssertion,
    ],
  };
}

test("limits and the declared sweep survive the canonical YAML", () => {
  const { ok, errors, manifest } = validateScenarioDraftInput(draft());
  assert.ok(ok, JSON.stringify(errors));
  const parsed = parseScenarioManifestYaml(canonicalizeScenarioYaml(manifest!));
  assert.deepEqual(parsed.default_sweep, sweep);
  assert.deepEqual((parsed.assertions[1] as NumericCloseAssertion).discretization_limits, { fem: { rtol: 0.02 } });
});

test("only the named discretization receives its limits; anything unknown gets the strict ones", () => {
  const rule = energy as unknown as NumericCloseAssertion;
  assert.equal(resolveAssertionLimits(rule, "fem").rtol, 0.02);
  for (const other of ["fdm", null, undefined, "", "bem"]) {
    assert.equal(resolveAssertionLimits(rule, other).rtol, 0.002);
  }
});

test("rejects limits that name another lane, another field, or an invalid value", () => {
  for (const discretization_limits of [
    { gpu: { rtol: 0.1 } },
    { fem: { max_rel_l2: 0.1 } },
    { fem: { rtol: -1 } },
    { fem: { rtol: "0.1" } },
    { fem: {} },
    [],
  ]) {
    const result = validateScenarioDraftInput(draft({ ...energy, discretization_limits }));
    assert.ok(
      result.errors.some((e) => e.code === "INVALID_DISCRETIZATION_LIMITS"),
      JSON.stringify(discretization_limits),
    );
  }
});

test("rejects a sweep that cannot support an order estimate", () => {
  for (const points of [[8, 16], [8, 32, 16], [8, 8, 16], [0, 8, 16]]) {
    const bad = { ...sweep, points: points.map((value) => ({ label: String(value), value })) };
    assert.ok(validateScenarioDraftInput(draft(energy, bad)).errors.some((e) => e.code === "INVALID_DEFAULT_SWEEP"));
  }
});

test("the operator's sweep replaces the declared one", () => {
  assert.deepEqual(resolveCampaignSweep({ default_sweep: sweep }, {}).sweep_points, sweep.points);
  const own = { sweep_param_name: "nx", sweep_points: [{ label: "64", value: 64 }] };
  assert.deepEqual(resolveCampaignSweep({ default_sweep: sweep }, own).sweep_points, own.sweep_points);
  assert.equal(resolveCampaignSweep({}, {}).sweep_points, undefined);
});

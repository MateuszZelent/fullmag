import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import test from "node:test";

import { analyzeMx3Source, renderVariantPlan, TestLabStore } from "../dist/index.js";

const anisenergy = readFileSync(
  new URL("../../../adapters/fullmag-scenarios/anisenergy-parity-convergence/reference.mx3", import.meta.url), "utf8",
);

test("studies with disabled demag request body meshes with no FEM demagnetization solver", () => {
  const catalog = JSON.parse(readFileSync(new URL("../../../catalog/repo-suites.json", import.meta.url), "utf8"));
  for (const id of ["anisenergy-parity-convergence", "regional-exchange-spatial-convergence"]) {
    const script = readFileSync(new URL("../../../adapters/fullmag-scenarios/" + id + "/scenario.py", import.meta.url), "utf8");
    const variants = catalog.scenarios.find(s => s.scenario_id === id).default_variants;
    const temporal = id.startsWith("anisenergy");
    for (const study_py of temporal ? [script, analyzeMx3Source(anisenergy).study_py] : [script]) {
      const { jobs } = renderVariantPlan({
        study_py, variants, include_mumax3_oracle: false,
        sweep_param_name: temporal ? "dt" : "nx", sweep_param_unit: temporal ? "fs" : "cells",
        sweep_points: (temporal ? [40, 20, 10] : [8, 16, 32]).map(value => ({ value, label: String(value) })),
      });
      const fem = jobs.filter(j => j.spec.discretization === "fem");
      assert.equal(fem.length, 6, id);
      assert.deepEqual(new Set(fem.map(j => j.spec.device)), new Set(["cpu", "gpu"]));
      for (const job of fem) {
        assert.equal(job.blocked, false);
        assert.ok(!job.spec.fem_demag && !job.spec.fem_airbox);
        assert.match(job.effective_script, /# Target: fem\/(?:gpu|cpu)\/double \(demag disabled, body-only\)/);
        assert.match(job.effective_script, /study\.disable_demag\(\)|study\.demag\(enabled=False\)/);
        assert.doesNotMatch(job.effective_script, /study\.(?:airbox\.auto|fem_demag_solver)\(/);
        if (temporal) {
          assert.doesNotMatch(job.effective_script, /study\.universe\(/);
          assert.match(job.effective_script, /minimum_element_size=2e-9,/);
          assert.match(job.effective_script, /maximum_element_size=2e-9,/);
          assert.match(job.effective_script, /algorithm_3d=1,/);
          assert.doesNotMatch(job.effective_script, /optimize="Netgen"/);
        } else {
          assert.match(job.effective_script, /study\.universe\(\s*mode="manual",\s*size=\(L, W, W\),[\s\S]*?padding=\(0\.0, 0\.0, 0\.0\)/);
          assert.match(job.effective_script, /study\.pbc\(x=False, y=True, z=True/);
          assert.match(job.effective_script, /study\.domain_mesh\(/);
          assert.doesNotMatch(job.effective_script, /study\.build_domain_mesh\(/);
          assert.match(job.effective_script, /rod\.mesh\(/);
          const size = "maximum_element_size=" + 64 / job.spec.sweep_param_numeric! + "e-9";
          assert.ok(job.effective_script.includes("study.universe.mesh(" + size + ")"));
          assert.ok(job.effective_script.split("rod.mesh(")[1]!.split(")")[0]!.includes(size));
        }
      }
    }
  }
});

function createEnergyStudy(store: TestLabStore, id: string, script: string) {
  return store.createScenarioDraft({
    scenario_id: id, title: "Energy ratio", goal: "Compare the original energy ratio",
    mode: "solver_headless", target: "fullmag-solver", profile: "fullmag-solver-gpu",
    source_kind: "mx3", entrypoint_source: "# two runs\n", package_files: { "reference.mx3": script },
    steps: [{ step_id: "solve", action: "Run both stages" }],
    assertions: [
      { assertion_id: "solver", step_id: "solve", kind: "solver.completed" },
      { assertion_id: "ratio", step_id: "solve", kind: "numeric.close",
        actual: { artifact: "observables.json", field: "energy_ratio_R" },
        reference: { field: "energy_ratio_R" }, expected_value: 0, atol: 1e-6, rtol: 0, unit: "1" },
    ],
  });
}

test("an independent oracle retry uses the original sweep script for the energy expectation", t => {
  const artifactsDir = mkdtempSync(path.join(tmpdir(), "fmv-oracle-retry-"));
  const store = new TestLabStore({ dbPath: ":memory:", artifactsDir });
  t.after(() => {
    store.close();
    rmSync(artifactsDir, { recursive: true, force: true });
  });
  const scenario = createEnergyStudy(store, "ratio-sweep", anisenergy);
  const launch = (value: number) => {
    const campaign = store.createComparisonCampaign(scenario.scenario_id, {
      variants: [], include_mumax3_oracle: true, mumax3_include_sweep: true, mumax3_force_rerun: true,
      sweep_param_name: "dt", sweep_param_unit: "fs", sweep_points: [{ label: String(value), value }],
    });
    const oracle = campaign.nodes.find(node => node.kind === "oracle");
    assert.ok(oracle?.lab_run_id && oracle.spec?.script_path && oracle.spec.effective_script_sha256);
    store.cancelRun(oracle.lab_run_id);
    return oracle.spec;
  };
  const first = launch(40);
  const latest = launch(20);
  assert.equal(first.script_path, latest.script_path);
  assert.notEqual(first.effective_script_sha256, latest.effective_script_sha256);

  const retry = store.enqueueRun({
    scenario_id: scenario.scenario_id, version_id: scenario.latest_version_id,
    environment_id: "env-mumax3-oracle", requested_profile: "mumax3-cuda-fp32",
    requested_solver_spec: first, force_rerun: true,
  });
  const job = store.claimNextAttempt({
    worker_type: "runner-solver", worker_id: "mx-retry", node_id: "host-retry",
    environment_ids: ["env-mumax3-oracle"], capabilities: ["gpu", "mumax3"],
  });
  assert.equal(job?.lab_run_id, retry.run.lab_run_id);
  const files = store.readAttemptPackageBundle(job!.attempt_id, scenario.latest_version.package_sha256)!.files;
  assert.equal(createHash("sha256").update(files[first.script_path!]!).digest("hex"), first.effective_script_sha256);
  assert.deepEqual(job!.energy_ratio_expect, { label: "energy_ratio_R", script_sha256: first.effective_script_sha256 });
});

test("the oracle receives only an unambiguous energy expectation bound to the exact script", (t) => {
  const artifactsDir = mkdtempSync(path.join(tmpdir(), "fmv-oracle-binding-"));
  const store = new TestLabStore({ dbPath: ":memory:", artifactsDir });
  t.after(() => {
    store.close();
    rmSync(artifactsDir, { recursive: true, force: true });
  });
  const label = "Relative energy non-conservation:";
  const source = anisenergy.replace('"energy_ratio_R"', JSON.stringify(label));
  for (const [index, script] of [
    source,
    source.replace("abs(dE0/dE1)", "0"),
    source + '\nexpect("Relative energy non-conservation:", 0, 0, 1e-6)\n',
  ].entries()) {
    const scenario = createEnergyStudy(store, "ratio-" + index, script);
    store.enqueueRun({
      scenario_id: scenario.scenario_id, environment_id: "env-mumax3-oracle",
      requested_profile: "mumax3-cuda-fp32",
      requested_solver_spec: { engine: "mumax3", device: "gpu", discretization: "fdm", precision: "single" },
    });
    const job = store.claimNextAttempt({
      worker_type: "runner-solver", worker_id: "mx-" + index, node_id: "host-" + index,
      environment_ids: ["env-mumax3-oracle"], capabilities: ["gpu", "mumax3"],
    });
    assert.ok(job);
    assert.deepEqual(job.energy_ratio_expect, index === 0
      ? { label, script_sha256: createHash("sha256").update(script).digest("hex") } : null);
    store.completeAttempt(job.attempt_id, {
      worker_id: "mx-" + index, lease_token: job.lease_token, lease_generation: job.lease_generation,
      status: "cancelled", target_confirmed_stopped: true,
    });
  }
});

test("the catalog and reassigned energy samples bind exactly one dimensionless anisenergy criterion", () => {
  const reused = anisenergy
    .replace("alpha = 1\nE1_0 := E_total.Get()", "before := E_total.get()\nalpha = 1")
    .replace("E1_1 := E_total.Get()", "after := E_total.Get()")
    .replace("dE1 := E1_1 - E1_0", "loss := after - before")
    .replace("alpha = 0\nE2_0 := E_total.Get()", "before = E_total.get()\nalpha = 0")
    .replace("E2_1 := E_total.Get()", "after = E_total.get()")
    .replace("dE0 := E2_1 - E2_0", "drift := after-before\nquotient := abs(drift/loss)")
    .replace('"energy_ratio_R", abs(dE0/dE1)', '"Relative energy non-conservation:", quotient');
  for (const source of [anisenergy, reused]) {
    const translated = analyzeMx3Source(source);
    assert.deepEqual(translated.diagnostics, []);
    assert.match(translated.study_py, /^import math$/m);
    assert.match(translated.study_py, /study\.solver\(integrator="rk4", fix_dt=2e-14, gamma=1\.7595e11 \* 4e-7 \* math\.pi\)/);
    const table = translated.study_py.indexOf('study.tableautosave(1e-12, quantities=["step", "t", "mx", "my", "mz", "e_total", "e_ani", "e_ex", "e_demag", "e_ext"])');
    assert.ok(table >= 0 && table < translated.study_py.indexOf("study.stages.add_run"));
    assert.equal(translated.study_py.match(/film\.m = fm\.texture\.uniform\(1\.0, 0\.0, 0\.1\)/g)?.length, 2);
    assert.equal(translated.extracted_expects.length, 1);
    const criterion = translated.extracted_expects[0]!;
    assert.equal(criterion.comparison_issue, undefined);
    assert.equal(criterion.observable_key, "energy_ratio_R");
    assert.equal(criterion.unit, "1");
    assert.equal(criterion.tolerance, 1e-6);
    assert.equal(criterion.expected_value, 0);
    assert.ok(source.split("\n")[criterion.line - 1]?.startsWith("expect("));
  }
});

test("the MuMax3 energy criterion requires the reference dynamics even in compound statements", () => {
  const check = (settings: string) => analyzeMx3Source(anisenergy.replace("Msat", settings + "\nMsat")).extracted_expects[0];
  for (const change of [
    "GammaLL = 2e11", "GammaLL *= 2", "DoPrecess = false", "Temp = 10", "Temp.SetRegion(1, 200)",
    "J = vector(1e12,0,0)", "J.Add(mask, 1)", "FrozenSpins = 1", "Ku2 = 1e4", "Ku2.SetRegion(1, 1e5)",
  ]) {
    assert.ok(check("unused := 0; " + change)?.comparison_issue, change);
  }
  const canonical = check("GammaLL=1.7595e11\nDoPrecess=true\nTemp=0\nJ=vector(0,0,0)\nKu2=0\nFrozenSpins=0");
  assert.equal(canonical?.comparison_issue, undefined);
  assert.equal(canonical?.observable_key, "energy_ratio_R");
});

test("a label alone cannot bind a missing, stale or mismatched anisenergy measurement", () => {
  for (const [from, to] of [
    ["E2_1 := E_total.Get()", "E2_1 := E1_1"],
    ["E1_1 := E_total.Get()", "E1_1 := E_total.Get()\nE1_0 = E1_1"],
    ["E1_1 - E1_0", "E1_0 - E1_1"],
    ["E2_0 := E_total.Get()", "E2_0 := E_anis.Get()"],
    ["dE0/dE1", "dE1/dE0"],
    ["dE0/dE1", "dE0/dE0"],
    ["alpha = 0\nE2_0", "alpha = 1\nE2_0"],
    ["m = uniform(1, 0, 0.1)\nalpha = 0", "alpha = 0"],
    ["m = uniform(1, 0, 0.1)\nalpha = 0", "m = uniform(0, 0, 1)\nalpha = 0"],
    ["Run(1e-9)\nE2_1", "Run(0.5e-9)\nE2_1"],
    ["Run(1e-9)\nE1_1", "Run(1e-9)\nRun(1e-9)\nE1_1"],
    ["Ku1 = 1e6", "Ku1 = 5e5"],
    ["EnableDemag = false", "EnableDemag = true"],
    ["alpha = 0\nE2_0", "alpha = 0\nm.SetRegion(1, uniform(0, 0, 1))\nE2_0"],
    ["Run(1e-9)\nE1_1", "Run(1e-9)\nSetGridsize(32, 10, 2)\nE1_1"],
    ["E2_1 := E_total.Get()", "E2_1 := E_total.Get()\ndE1 = 1"],
  ] as const) {
    const modified = anisenergy.replace(from, to);
    assert.notEqual(modified, anisenergy);
    const [criterion] = analyzeMx3Source(modified).extracted_expects;
    assert.ok(criterion?.comparison_issue, from + " -> " + to);
  }
});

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

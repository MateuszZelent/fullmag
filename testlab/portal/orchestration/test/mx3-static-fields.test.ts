import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import test from "node:test";

import {
  analyzeMx3Source, bridgeOutputToTranslateResponse, buildAssertionsFromMx3BridgeOutput,
  generateVariantScript, renderVariantPlan, translateMx3WithAstBridge,
} from "../dist/study-codegen.js";

const mesh = "N := 2\nc := 1e-9\nsetgridsize(N, N, N)\nsetcellsize(c, c, c)\nMsat = 1 / mu0\ntol := 5e-4\n";
const directions = ["1, 0, 0", "0, 1, 0", "0, 0, 1"];
const axes = ["x", "y", "z"];
const original = new URL("../../../../external_solvers/3/test/demagcube.mx3", import.meta.url);
// CI checkouts without the MuMax3 submodule still exercise the same nine commands.
const cube = existsSync(original) ? readFileSync(original, "utf8") : mesh +
  directions.map((m, i) => [
    "m = uniform(" + m + ")",
    ...axes.map((axis, j) => 'expect("k' + axes[i] + axis + '", B_demag.Average()[' + j + "], " +
      (i === j ? "-1./3." : "0") + ", tol)"),
  ].join("\n")).join("\n\n");

test("the Hub AST bridge and the portal independently identify the same nine cube components", async () => {
  const bridge = await translateMx3WithAstBridge(cube);
  const translated = bridgeOutputToTranslateResponse(bridge);
  const independent = analyzeMx3Source(cube);
  assert.equal(translated.translator_source, "fullmag_importer");
  assert.equal(translated.fidelity_status, "verified");
  assert.equal(translated.static_probes_detected, 3);
  assert.deepEqual(translated.static_demag_bindings, independent.static_demag_bindings);
  assert.deepEqual(buildAssertionsFromMx3BridgeOutput(bridge).map(rule => rule.actual.field),
    independent.extracted_expects.map(item => item.observable_key));
  assert.equal(translated.study_py.match(/add_static_probe\(/g)?.length, 3);
  assert.doesNotMatch(translated.study_py, /add_run\(|1e-17/);
  const offline = bridgeOutputToTranslateResponse(await translateMx3WithAstBridge(cube, { pythonExecutable: null }));
  assert.equal(offline.fidelity_status, "blocked_by_fidelity");
  assert.equal(offline.static_probes_detected, 3);
  assert.deepEqual(offline.static_demag_bindings, translated.static_demag_bindings);
  const rejected = { ...bridge, extracted_expects: bridge.extracted_expects.map(
    ex => ({ ...ex, comparison_issue: "unmapped" }),
  ) };
  assert.deepEqual(buildAssertionsFromMx3BridgeOutput(rejected, { mode: "oracle_mumax3" }), []);
});

test("demagcube evaluates nine T components at three static magnetizations without an LLG step", () => {
  const result = analyzeMx3Source(cube);
  assert.deepEqual(result.detected_grid, [2, 2, 2]);
  assert.deepEqual(result.detected_cell_m, [1e-9, 1e-9, 1e-9]);
  assert.equal(result.stages_detected, 3);
  assert.equal(result.static_probes_detected, 3);
  assert.equal(result.fidelity_status, "verified");
  assert.deepEqual(result.diagnostics, []);
  assert.equal(result.extracted_expects.length, 9);
  for (const [index, item] of result.extracted_expects.entries()) {
    const i = Math.floor(index / 3);
    const j = index % 3;
    assert.equal(item.label, "k" + axes[i] + axes[j]);
    assert.equal(item.observable_key, item.label);
    assert.equal(item.component, axes[j]);
    assert.equal(item.unit, "T");
    assert.equal(item.expected_value, i === j ? -1 / 3 : 0);
    assert.equal(item.tolerance, 5e-4);
    assert.equal(item.comparison_issue, undefined);
    assert.ok(cube.split("\n")[item.line - 1]!.includes(item.label));
  }
  assert.ok(Math.abs(Number(result.study_py.match(/^film\.Ms = (.+)$/m)?.[1]) * 4e-7 * Math.PI - 1) < 1e-11);
  for (const script of [result.study_py, result.fem_study_py!]) {
    assert.match(script, /^study\.disable_exchange\(\)/m);
    assert.match(script, /^study\.demag\(/m);
    assert.doesNotMatch(script, /\.add_(?:run|relax|minimize)\(|\.exchange\(|\.save\(|\bfix_dt\b|0\.333333|5e-4/);
    const actions = script.split("\n").filter(line => /^film\.m =|^study\.stages\./.test(line));
    assert.deepEqual(actions, directions.flatMap((m, i) => [
      "film.m = fm.texture.uniform(" + m.replace(/\d/g, "$&.0") + ")",
      'study.stages.add_static_probe(stage_id="probe_' + (i + 1) + '", quantity="B_demag")',
    ]));
    assert.match(script, /^def compute_observables\(results\):/m);
    for (const [index, item] of result.extracted_expects.entries()) {
      const probe = Math.floor(index / 3) + 1;
      const binding = '"' + item.label + '": by_id["probe_' + probe + '"]["field_averages"]["B_demag"][' + index % 3 + ']';
      assert.ok(script.includes(binding), binding);
    }
  }
});

test("static probes preserve assignment order and bind aliases to the instant of measurement", () => {
  const result = analyzeMx3Source(mesh + [
    "m = uniform(-1, .125, 0)",
    "earlier := B_demag.Average()",
    "m.Set(uniform(0, 0, -1))",
    'expect("z", b_DEMAG . average ( ) [ 0 ], 0.123456, 2 * tol)',
    'expect("renamed", earlier[2], 0, 0)',
    "m = uniform(0, 0, -1)",
    'expect("P", B_demag.Average()[1], 0, tol)',
  ].join("\n"));
  assert.equal(result.fidelity_status, "verified");
  assert.equal(result.static_probes_detected, 3);
  assert.deepEqual(result.extracted_expects.map(e => [e.observable_key, e.component, e.tolerance]), [
    ["z", "x", 1e-3], ["renamed", "z", 0], ["P", "y", 5e-4],
  ]);
  assert.match(result.study_py, /film\.m = fm\.texture\.uniform\(-1\.0, 0\.125, 0\.0\)/);
  assert.doesNotMatch(result.study_py, /0\.123456/);
  assert.ok(result.study_py.includes('"renamed": by_id["probe_1"]["field_averages"]["B_demag"][2]'));
  assert.ok(result.study_py.includes('"z": by_id["probe_2"]["field_averages"]["B_demag"][0]'));
  assert.ok(result.study_py.includes('"P": by_id["probe_3"]["field_averages"]["B_demag"][1]'));
});

const state = "m = uniform(0, 1, 0)\n";
const field = 'expect("F", B_demag.Average()[1], -0.3, tol)';
test("arbitrary labels use the MuMax3 oracle namespace for collisions and reserved observables", () => {
  const names = ["q", "q r", "q_r", "mx", "E_total", "mz_final", "energy_ratio_R", "stages_executed",
    "ovf_active_cells", "ovf_m_norm_max_err", "constructor", "__proto__", "siła: [y]", 'x"); print("label'];
  const source = mesh + state + names.map(name =>
    "expect(" + JSON.stringify(name) + ", B_demag.Average()[1], 0, tol)").join("\n");
  const result = analyzeMx3Source(source);
  assert.equal(result.fidelity_status, "verified");
  assert.equal(result.static_probes_detected, 1);
  const keys = names.map(name => name === "q" ? name : "expect:" + name);
  assert.deepEqual(result.extracted_expects.map(e => e.observable_key), keys);
  for (const key of keys) {
    assert.ok(result.study_py.includes(JSON.stringify(key) + ': by_id["probe_1"]["field_averages"]["B_demag"][1]'));
  }
  assert.doesNotMatch(result.study_py, /; print\("label/);
});

test("unsafe static input and unbound comparisons never synthesize dynamics or observables", () => {
  for (const source of [
    mesh + field,
    mesh + field + "\n" + state,
    mesh.replace("Msat", "missing") + state + field,
    mesh.replace("1 / mu0", "0") + state + field,
    mesh.replace("N := 2", "N := 2.5") + state + field,
    mesh.replace("c := 1e-9", "c := 1e308") + state + field,
    mesh.replace("setcellsize(c, c, c)", "") + state + field,
    mesh + "m = uniform(0, 0, 0)\n" + field,
    mesh + "m = randommag()\n" + field,
    mesh + state + "EnableDemag = false\n" + field,
    mesh + state + "SetGeom(ellipsoid(c,c,c))\n" + field,
    mesh + state + "SetPBC(1,0,0)\n" + field,
    mesh + state + "m.SetRegion(1, uniform(0,0,-1))\n" + field,
    mesh + state + "if false {\n" + field + "\n}",
    mesh + state + "Msat = 1e6\n" + field,
    mesh + state + "SetGridSize(4,4,4)\n" + field,
    mesh + state + "Run(0)\n" + field,
    mesh + state + "Run(unknown())\n" + field,
    mesh + state + field + "\n" + field,
    mesh + state + field.replace("[1]", "[3]"),
    mesh + state + field.replace("tol)", "-1)"),
    mesh + state + field.replace("-0.3", "unknown()"),
    mesh + state + field.replace('"F"', 'label()'),
  ]) {
    const result = analyzeMx3Source(source);
    assert.equal(result.fidelity_status, "warning", source);
    assert.ok(result.extracted_expects.length, source);
    assert.ok(result.extracted_expects.every(e => !!e.comparison_issue), source);
    assert.equal(result.stages_detected, 0, source);
    assert.doesNotMatch(result.study_py, /add_run|add_static_probe|compute_observables|unknown\(\)|label\(\)/, source);
  }
});

test("unsupported readings require review, including mixed dynamic and static protocols", () => {
  const partial = analyzeMx3Source(mesh + state + field + '\nexpect("bad", B_demag.Average()[4], 0, tol)');
  assert.equal(partial.fidelity_status, "warning");
  assert.equal(partial.extracted_expects[0]?.observable_key, "F");
  assert.ok(partial.extracted_expects[1]?.comparison_issue);
  const skipped = partial.extracted_expects[1]!;
  assert.deepEqual(partial.diagnostics, [{
    line: skipped.line, construct: "unsupported_expectation", symbol: "bad",
    message: skipped.comparison_issue, severity: "partial",
  }], "saved versions must retain the skipped expectation and its location");
  assert.doesNotMatch(partial.study_py, /"bad":/);
  const mixed = analyzeMx3Source(mesh + state + field + "\nrun(1e-9)");
  assert.equal(mixed.fidelity_status, "warning");
  assert.ok(mixed.extracted_expects[0]?.comparison_issue);
  assert.equal(mixed.stages_detected, 1);
  assert.doesNotMatch(mixed.study_py, /add_static_probe|compute_observables/);
  assert.equal(analyzeMx3Source("Run(1e-9)\nexpect(\"undetermined\", m.average()[0], unknown(), 1)").fidelity_status, "warning");
});

test("malformed expectations are never silently dropped from translation fidelity", () => {
  for (const command of [
    'expect("bad", B_demag.Average()[0], 0)',
    'expectv("bad", m.average(), vector(0,1,0))',
  ]) {
    const result = analyzeMx3Source(mesh + state + "Run(1e-9)\n" + command);
    assert.equal(result.fidelity_status, "warning", command);
    assert.ok(result.diagnostics.some(d => d.construct === "unsupported_expectation"), command);
  }
});

test("FDM and FEM variants never retrofit a time step or postpone FEM mesh creation until after a probe", () => {
  const base = analyzeMx3Source(mesh + state + field).study_py;
  for (const discretization of ["fdm", "fem"] as const) {
    for (const device of ["cpu", "gpu"] as const) {
      const code = generateVariantScript(base, {
        engine: "fullmag", device, discretization, precision: "double", integrator: "rk4",
        sweep_param_name: "dt", sweep_param_value: "1e-14",
        ...(discretization === "fem" ? {
          fem_demag: "poisson_robin",
          fem_airbox: { mode: "manual", padding_factor: 4, boundary: "poisson_robin", hmax_nm: 2, growth_rate: 1.3 },
        } as const : {}),
      });
      assert.match(code, /study\.stages\.add_static_probe\(/);
      assert.doesNotMatch(code, /\.solver\(|fix_dt|\.save\(|\.add_run\(/);
      if (discretization === "fem") {
        assert.match(code, /study\.build_domain_mesh\(\)/);
        assert.ok(code.indexOf("build_domain_mesh") < code.indexOf("add_static_probe"));
      }
    }
  }
});

const variant = {
  variant_id: "fdm-cpu", label: "FDM CPU", enabled: true,
  spec: { engine: "fullmag", discretization: "fdm", device: "cpu", precision: "double" },
} as const;

test("time step sweeps block only static scripts and never alter a static MuMax3 reference", () => {
  const study_py = analyzeMx3Source(cube).study_py;
  const dynamic = analyzeMx3Source(mesh + state + "Run(1e-9)").study_py;
  const mixed = study_py.replace("def compute_observables", 'study.stages.add_run(1e-9, stage_id="run")\n\ndef compute_observables');
  for (const sweep_param_name of ["dt", "FixDt", "fix_dt"]) {
    const sweep = {
      sweep_param_name, sweep_param_unit: "fs", sweep_points: [{ label: "21", value: 21 }, { label: "42", value: 42 }],
      include_mumax3_oracle: true, mumax3_include_sweep: true,
    };
    const plan = renderVariantPlan({ ...sweep, study_py, variants: [variant], reference_mx3: cube });
    assert.equal(plan.blocked_simulations, 4);
    assert.equal(plan.runnable_simulations, 0);
    for (const job of plan.jobs) {
      assert.match(job.block_reason ?? "", /kroku czasu/);
      if (job.spec.engine === "mumax3") assert.equal(job.effective_script, cube);
      else assert.doesNotMatch(job.effective_script, /^study\.solver\(|^\s*fix_dt\s*=/m);
    }

    const overrides = renderVariantPlan({
      ...sweep, study_py: dynamic, reference_mx3: mesh + state + "Run(1e-9)",
      variants: [variant, { ...variant, variant_id: "mixed", override_script: mixed },
        { ...variant, variant_id: "static", override_script: study_py }],
    });
    assert.deepEqual(overrides.jobs.filter(job => job.blocked).map(job => job.variant_id), ["static", "static"]);
    assert.equal(overrides.runnable_simulations, 6);
    assert.ok(overrides.jobs.filter(job => job.variant_id === "fdm-cpu")
      .every(job => /^study\.solver\([^\n]*fix_dt=/m.test(job.effective_script)));
  }
  const spatial = renderVariantPlan({ study_py, variants: [variant], sweep_param_name: "nx",
    sweep_points: [{ label: "4", value: 4 }], sweep_param_unit: "cells" });
  assert.equal(spatial.runnable_simulations, 1);
  assert.match(spatial.jobs[0]!.effective_script, /study\.cell\(5e-10,/);
});

test("static variant plans preserve CPU/GPU and precision, including existing unsupported combinations", () => {
  const study_py = analyzeMx3Source(cube).study_py;
  const variants = (["fdm", "fem"] as const).flatMap(discretization =>
    (["cpu", "gpu"] as const).flatMap(device =>
      (["single", "double"] as const).map(precision => ({
        ...variant, variant_id: [discretization, device, precision].join("-"),
        spec: { ...variant.spec, discretization, device, precision },
      }))));
  const plan = renderVariantPlan({ study_py, variants });
  assert.equal(plan.jobs.length, 8);
  for (const job of plan.jobs) {
    const { precision, device, discretization } = job.spec;
    assert.equal(job.blocked, precision === "single" && (device === "cpu" || discretization === "fem"));
    assert.ok(job.effective_script.includes('study.device("' + device + '", precision="' + precision + '")'));
    assert.ok(job.effective_script.includes('study.engine("' + discretization + '")'));
  }
});

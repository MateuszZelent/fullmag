import assert from "node:assert/strict";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import test from "node:test";
import { STATIC_DEMAG_CERTIFICATE, verifyStaticDemag } from "@testlab/verification";
import { analyzeMx3Source, TestLabStore } from "../dist/index.js";

function evidence() {
  const axes = ["x", "y", "z"];
  const observables: Record<string, number> = { stages_executed: 3 };
  const bindings = [];
  const checks = [];
  const stage_boundaries = [];
  for (const [i, name] of axes.entries()) {
    const stage_id = "probe_" + (i + 1);
    const run_id = "native_" + i;
    const m = axes.map((_, j) => Number(i === j));
    // Distinct off-diagonal values expose axis and stage mix-ups even inside the physics tolerance.
    const average = axes.map((_, j) => i === j ? -265258 : 3 * i + j);
    for (const [axis, component] of axes.entries()) {
      const key = "k" + name + component;
      bindings.push({ key, stage_id, axis, m: m.map(x => 2 * x) });
      observables[key] = (4e-7 * Math.PI) * average[axis]!;
    }
    const observed = { run_id, accepted_solver_steps: 0, time_s: 0, step: 0, dt_s: 0, m };
    checks.push({
      check_id: "static_field_probe_" + stage_id, label: stage_id, severity: "error" as const,
      expected: {}, observed, passed: true,
    });
    const start = { time: 0, mx: m[0], my: m[1], mz: m[2] };
    const static_field_probe = { quantity: "H_demag", unit: "A/m", time_s: 0, step: 0, magnetic_volume_m3: 8e-27, average };
    stage_boundaries.push({ stage_id, run_id, start, end: { ...start }, static_field_probe });
  }
  const series = { x_label: "t", x_unit: "s", x: [0], stage_boundaries };
  return { bindings, series, observables, checks, target: "native_2" };
}

test("all nine static demag readings use native averages, independent of expect order", () => {
  const input = evidence();
  input.bindings.reverse();
  const certificate = verifyStaticDemag(input);
  assert.equal(certificate.check_id, STATIC_DEMAG_CERTIFICATE);
  assert.equal(certificate.severity, "error");
  assert.equal(certificate.passed, true, String(certificate.observed));
});

test("a single component may use a custom key and a non-unit initial direction", () => {
  const { series, checks } = evidence();
  const first = series.stage_boundaries[0]!;
  const check = checks[0]!;
  check.observed.m = [0.6, -0.8, 0];
  for (const point of [first.start, first.end]) Object.assign(point, { mx: 0.6, my: -0.8 });
  const result = verifyStaticDemag({
    bindings: [{ key: "expect:field y", stage_id: first.stage_id, axis: 1, m: [3, -4, 0] }],
    checks: [check], target: first.run_id, series: { ...series, stage_boundaries: [first] },
    observables: { stages_executed: 1, "expect:field y": 1.2566370614359173e-6 },
  });
  assert.equal(result.passed, true, String(result.observed));
});

test("a passing worker check cannot certify forged hook values, components or magnetization", () => {
  const changes: Record<string, (input: ReturnType<typeof evidence>) => void> = {
    absent: e => { delete e.observables.kzz; },
    hardcoded: e => { e.observables.kxx = -1 / 3; },
    transposed: e => { e.observables.kxy = e.observables.kyx!; },
    overwritten: e => { e.series.stage_boundaries[1]!.static_field_probe.average[0] = 0; },
    unit: e => { e.series.stage_boundaries[0]!.static_field_probe.unit = "T"; },
    quantity: e => { e.series.stage_boundaries[0]!.static_field_probe.quantity = "H_eff"; },
    volume: e => { e.series.stage_boundaries[0]!.static_field_probe.magnetic_volume_m3 = 0; },
    invalid: e => { e.series.stage_boundaries[0]!.static_field_probe.average[0] = NaN; },
    direction: e => { e.bindings[1]!.m = [0, 1, 0]; },
    zero: e => { e.bindings[0]!.m = [0, 0, 0]; },
    reset: e => { e.series.stage_boundaries[0]!.start.mx = 0; },
    drift: e => { e.series.stage_boundaries[2]!.end.mz = 0.9; },
    wrongCheck: e => { e.checks[0]!.observed.m = [0, 1, 0]; },
    noBindings: e => { e.bindings.length = 0; },
    wrongAxis: e => { e.bindings[0]!.axis = 3; },
    repeatedKey: e => { e.bindings[1]!.key = "kxx"; },
  };
  for (const [name, change] of Object.entries(changes)) {
    const input = evidence();
    change(input);
    assert.equal(verifyStaticDemag(input).passed, false, name);
  }
});

test("only independent, complete zero-duration probes certify a static study", () => {
  const changes: Record<string, (input: ReturnType<typeof evidence>) => void> = {
    target: e => { e.target = "native_1"; },
    repeatedRun: e => { e.series.stage_boundaries[1]!.run_id = e.checks[1]!.observed.run_id = "native_0"; },
    placeholder: e => { e.series.stage_boundaries[0]!.run_id = e.checks[0]!.observed.run_id = "exec_0"; },
    stage: e => { e.series.stage_boundaries[0]!.stage_id = "probe_2"; },
    missing: e => { e.series.stage_boundaries.pop(); },
    unrelated: e => { e.checks[0]!.observed.run_id = "another"; },
    ambiguous: e => { e.checks.push(e.checks[0]!); },
    failed: e => { e.checks[1]!.passed = false; },
    noCheck: e => { e.checks.pop(); },
    steps: e => { e.checks[0]!.observed.accepted_solver_steps = 1; },
    dt: e => { e.checks[0]!.observed.dt_s = 1e-17; },
    step: e => { e.series.stage_boundaries[0]!.static_field_probe.step = 1; },
    time: e => { e.series.stage_boundaries[1]!.static_field_probe.time_s = 1e-17; },
    trace: e => { e.series.x.push(1e-17); },
  };
  for (const [name, change] of Object.entries(changes)) {
    const input = evidence();
    change(input);
    assert.equal(verifyStaticDemag(input).passed, false, name);
  }
  assert.equal(verifyStaticDemag({ ...evidence(), series: null }).passed, false);
  assert.equal(verifyStaticDemag({ ...evidence(), observables: null }).passed, false);
});

test("the portal independently binds the saved .mx3 to the solver measurements before accepting a verdict", t => {
  const artifactsDir = mkdtempSync(path.join(tmpdir(), "testlab-static-demag-"));
  const store = new TestLabStore({ dbPath: path.join(artifactsDir, "db"), artifactsDir });
  t.after(() => { store.close(); rmSync(artifactsDir, { recursive: true, force: true }); });
  const scenario_id = "static-demag-evidence";
  const { bindings } = evidence();
  const mx3 = [
    "SetGridSize(2, 2, 2)", "SetCellSize(1e-9, 1e-9, 1e-9)", "Msat = 1 / mu0",
    ...bindings.flatMap(({ m, key, axis }) => [
      ...(axis === 0 ? ["m = uniform(" + m.join(", ") + ")"] : []),
      'expect("' + key + '", B_demag.Average()[' + axis + '], ' + (m[axis] ? "-1./3." : "0") + ', 5e-4)',
    ]),
  ].join("\n");
  const translated = analyzeMx3Source(mx3);
  assert.equal(translated.static_probes_detected, 3);
  store.createScenarioDraft({
    scenario_id, title: "Demag cube", goal: "Check independent evidence of static demag readings.",
    mode: "solver_headless", target: "fullmag-solver", profile: "fullmag-solver-cpu",
    evidence_tier: "legacy_compat", source_kind: "mx3", entrypoint_source: translated.study_py,
    package_files: { "reference.mx3": mx3 },
    steps: [{ step_id: "solve", action: "Measure" }],
    assertions: [
      { assertion_id: "completed", step_id: "solve", kind: "solver.completed" },
      ...bindings.map(({ key, m, axis }) => ({
        assertion_id: key, step_id: "solve", kind: "numeric.close" as const,
        actual: { artifact: "observables.json", field: key }, reference: { field: key },
        expected_value: m[axis] ? -1 / 3 : 0, atol: 5e-4, rtol: 0, unit: "T",
      })),
    ],
  });
  const spec = { engine: "fullmag", discretization: "fdm", device: "cpu", precision: "double" } as const;
  const request = { scenario_id, target_commit: "a".repeat(40), requested_solver_spec: spec };
  const complete = (forge: boolean) => {
    store.enqueueRun({ ...request, force_rerun: true });
    const job = store.claimNextAttempt({
      worker_id: "solver", worker_type: "runner-solver",
      capabilities: ["python3", "cpu"], environment_ids: ["env-fullmag-solver"],
    })!;
    const lease = { worker_id: "solver", lease_token: job.lease_token, lease_generation: job.lease_generation };
    const input = evidence();
    // Both values meet the original scientific tolerance. Only one was measured.
    if (forge) input.observables.kxx = -1 / 3;
    for (const [relative_path, data] of Object.entries({
      "observables.json": input.observables, "series.json": input.series,
    })) {
      store.uploadAttemptArtifact(job.attempt_id, {
        ...lease, relative_path, content_type: "application/json",
        content_base64: Buffer.from(JSON.stringify(data)).toString("base64"),
      });
    }
    return store.completeAttempt(job.attempt_id, {
      ...lease, status: "completed", resolved_profile: job.requested_profile, target_execution_id: input.target,
      solver_completed: true, resolved_solver_spec: spec, solver_duration_ms: 100,
      executed_commit_sha: request.target_commit, fidelity_status: "verified",
      fidelity_checks: [...input.checks, { ...verifyStaticDemag(input), passed: true }],
      telemetry: {
        requested_profile: job.requested_profile, resolved_profile: job.requested_profile, target_execution_id: input.target,
        telemetry_profile_version: "telemetry/v1", telemetry_complete: true, missing_required_metrics: [],
        cpu_time_s: 0.1, cpu_avg_pct: 50, cpu_peak_pct: 80, ram_peak_bytes: 4096,
        gpu_device_id: null, gpu_driver_version: null, gpu_avg_util_pct: null, gpu_peak_util_pct: null,
        vram_peak_bytes: null, gpu_devices: [], telemetry_jsonl_path: null, telemetry_jsonl_sha256: null,
      },
    });
  };
  const forged = complete(true);
  assert.equal(forged.physics_verdict, "blocked_by_fidelity");
  assert.equal(forged.fidelity_status, "diverged");
  assert.equal(forged.verdict, "failed");
  const valid = complete(false);
  assert.equal(valid.verdict, "passed", valid.attempts[0]?.result?.verification_reasons.join(", "));
  // A damaged entrypoint must not turn a static job into an exempt time study.
  const snapshot = store.getScenario(scenario_id)!.latest_version;
  writeFileSync(path.join(artifactsDir, "packages", snapshot.package_sha256, snapshot.entrypoint),
    "study.stages.add_run(duration=1e-17)\n");
  const damaged = complete(false);
  assert.equal(damaged.physics_verdict, "blocked_by_fidelity");
  assert.equal(damaged.verdict, "failed");
});

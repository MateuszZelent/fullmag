import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { test, type TestContext } from "node:test";
import { canonicalSolverSpecHash, TestLabStore } from "../dist/index.js";

function fixture(t: TestContext, { vector = false, checkControl = false } = {}) {
  const artifactsDir = mkdtempSync(path.join(tmpdir(), "testlab-comparison-"));
  const store = new TestLabStore({ dbPath: ":memory:", artifactsDir });
  t.after(() => {
    store.close();
    rmSync(artifactsDir, { recursive: true, force: true });
  });
  const scenarioId = "compare-field";
  const ref = vector ? store.registerReferenceArtifact({
    name: "field-vector", unit: "mT", data: { field: [1, 1000] },
    source_description: "Independent measurement", approved_by: "qa",
  }) : null;
  store.createScenarioDraft({
    scenario_id: scenarioId, title: "Field comparison", goal: "Compare measurements against a selected run",
    mode: "solver_headless", target: "fullmag-solver", profile: "fullmag-solver-cpu",
    evidence_tier: "legacy_compat", entrypoint_source: "# study\n",
    steps: [{ step_id: "s1", action: "Measure" }],
    assertions: [
      { assertion_id: "solver", step_id: "s1", kind: "solver.completed" },
      {
        assertion_id: "field", step_id: "s1", kind: "numeric.close",
        actual: { artifact: "observables.json", field: "field" },
        reference: { field: "field", sha256: ref?.sha256 },
        expected_value: ref ? undefined : 10, atol: 1, rtol: 0.2, unit: "mT",
      },
      ...(checkControl ? [{
        assertion_id: "control", step_id: "s1", kind: "numeric.close" as const,
        actual: { artifact: "observables.json", field: "control" },
        reference: { field: "control" }, expected_value: 0, atol: 0.1, rtol: 0, unit: "mT",
      }] : []),
    ],
  });
  const spec = { engine: "fullmag", discretization: "fdm", device: "cpu", precision: "double" } as const;
  const commit = "b".repeat(40);
  type ExpectedResult = "passed" | "failed" | "diverged";
  const finish = (value: number | number[] | ((step: number) => number), extra: object = {}, trajectory?: object,
                  expected: ExpectedResult = "passed") => {
    const diverged = expected === "diverged";
    const job = store.claimNextAttempt({
      worker_id: "solver", worker_type: "runner-solver",
      capabilities: ["python3", "cpu"], environment_ids: ["env-fullmag-solver"],
    });
    assert.ok(job);
    const lease = { worker_id: "solver", lease_token: job.lease_token, lease_generation: job.lease_generation };
    const upload = (relative_path: string, data: object) => store.uploadAttemptArtifact(job.attempt_id, {
      ...lease, relative_path, content_type: "application/json",
      content_base64: Buffer.from(JSON.stringify(data)).toString("base64"),
    });
    const observed = typeof value === "function" ? value(job.requested_solver_spec!.sweep_param_numeric!) : value;
    upload("observables.json", { field: { value: observed, unit: "mT" }, ...extra });
    if (trajectory) upload("series.json", {
      x_key: "time_s", x_label: "t", x_unit: "s", x: [0, 1],
      channels: { field: { unit: "mT", values: [0, 8] } }, ...trajectory,
    });
    const id = "target-" + job.attempt_id;
    const run = store.completeAttempt(job.attempt_id, {
      ...lease, status: "completed", resolved_profile: job.requested_profile, target_execution_id: id,
      solver_completed: true, resolved_solver_spec: spec, fidelity_status: diverged ? "diverged" : "verified",
      solver_duration_ms: 100,
      executed_commit_sha: commit,
      telemetry: {
        requested_profile: job.requested_profile, resolved_profile: job.requested_profile, target_execution_id: id,
        telemetry_profile_version: "telemetry/v1", telemetry_complete: true, missing_required_metrics: [],
        cpu_time_s: 0.1, cpu_avg_pct: 50, cpu_peak_pct: 80, ram_peak_bytes: 4096,
        gpu_device_id: null, gpu_driver_version: null, gpu_avg_util_pct: null, gpu_peak_util_pct: null,
        vram_peak_bytes: null, gpu_devices: [], telemetry_jsonl_path: null, telemetry_jsonl_sha256: null,
      },
    });
    if (diverged) assert.equal(run.fidelity_status, "diverged");
    else assert.equal(run.verdict, expected, run.attempts[0]?.result?.verification_reasons.join(", "));
    return run.lab_run_id;
  };
  const record = (value: number | number[], extra: object = {}, trajectory?: object, sweep?: object,
                  expected: ExpectedResult = "passed") => {
    store.enqueueRun({
      scenario_id: scenarioId, environment_id: "env-fullmag-solver", requested_solver_spec: { ...spec, ...sweep },
      target_commit: commit, force_rerun: true,
    });
    return finish(value, extra, trajectory, expected);
  };
  const compare = (runIds: string[], baselineRunId: string, metricKey = "field") =>
    store.compareStudyResults({ scenarioId, runIds, baselineRunId, metricKey });
  return { record, finish, compare, store, scenarioId, spec, commit };
}

test("parity uses the exact sweep coordinate in seconds even for femtosecond steps", t => {
  const { finish, store, scenarioId, spec, commit } = fixture(t);
  const campaign = store.createComparisonCampaign(scenarioId, {
    target_commit: commit, force_rerun: true, sweep_param_name: "dt", sweep_param_unit: "s",
    sweep_points: [{ value: 2e-14, label: "20 fs" }, { value: 1e-14, label: "10 fs" }],
    variants: ["reference", "candidate"].map(variant_id => ({
      variant_id, label: variant_id, enabled: true, spec, override_script: "# " + variant_id + "\n",
    })),
  });
  assert.equal(campaign.run_ids.length, 4);
  const observation = (step: number) => step === 1e-14 ? 9 : 11;
  for (const _ of campaign.run_ids) finish(observation);
  const results: number[] = [];
  for (const lab_run_id of campaign.run_ids) {
    const req = store.getRun(lab_run_id)!.requested_solver_spec!;
    if (req.variant_id !== "candidate") continue;
    const preview = store.evaluateDraftCriteria(scenarioId, {
      lab_run_id, assertions: [{
        assertion_id: "match", step_id: "s1", kind: "parity.close",
        actual: { artifact: "observables.json", field: "field" },
        baseline: { source: "baseline_variant", variant_id: "reference", field: "field" },
        atol: 1e-4, rtol: 0, unit: "mT",
      }],
    });
    assert.equal(preview.results[0]?.expected, observation(req.sweep_param_numeric!));
    assert.equal(preview.would_pass, true);
    results.push(preview.results[0]!.expected!);
  }
  assert.deepEqual(results.sort((a, b) => a - b), [9, 11]);

  // The plot uses one selected reference, unlike the per-point parity assertions.
  const secondReference = campaign.run_ids.find(id => {
    const request = store.getRun(id)!.requested_solver_spec!;
    return request.variant_id === "reference" && request.sweep_param_numeric === 1e-14;
  });
  assert.ok(secondReference);
  for (const baselineRunId of [undefined, secondReference]) {
    const view = store.compareStudyResults({ scenarioId, campaignId: campaign.campaign_id, metricKey: "field", baselineRunId });
    const expectedBase = baselineRunId ?? campaign.baseline_run_id;
    assert.equal(view.baseline_run_id, expectedBase);
    assert.deepEqual(view.channels.filter(ch => ch.is_baseline).map(ch => ch.run_id), [expectedBase]);
    const selectedStep = baselineRunId ? 1e-14 : 2e-14;
    for (const ch of view.channels) {
      const step = store.getRun(ch.run_id)!.requested_solver_spec!.sweep_param_numeric!;
      assert.deepEqual(ch.y_values, [observation(step)]);
      assert.equal(ch.physics_verdict, "passed");
      if (step === selectedStep) {
        assert.deepEqual(ch.delta_values, [0]);
        assert.equal(ch.passed, true);
        assert.equal(ch.speedup_vs_baseline, 1);
      } else {
        assert.deepEqual(ch.delta_values, []);
        assert.equal(ch.comparison_issue, "sweep_mismatch");
        assert.equal(ch.max_abs_error, null);
        assert.equal(ch.tolerance_budget_pct, null);
        assert.equal(ch.passed, null);
        assert.equal(ch.speedup_vs_baseline, null);
      }
    }
  }
});

test("trajectories keep their raw samples when the reference is at another sweep point", t => {
  const { record, compare } = fixture(t);
  const step = { sweep_param_name: "dt", sweep_param_numeric: 10, sweep_param_unit: "fs", sweep_param_value: "10" };
  const base = record(10, {}, {}, step);
  const same = record(10, {}, {}, { ...step, sweep_param_value: "10 fs" });
  const independent = record(10, {}, {});
  const different = [
    { ...step, sweep_param_unit: "ps" },
    { ...step, sweep_param_name: "h" },
    { ...step, sweep_param_numeric: 20 },
    { ...step, sweep_param_numeric: null },
  ].map(sweep => record(10, {}, { x: [0, 3] }, sweep));
  const view = compare([base, same, ...different, independent], base);
  assert.deepEqual(view.x_values, [0, 1]);
  assert.deepEqual(view.channels[1]?.delta_values, [0, 0]);
  for (const ch of view.channels.slice(2)) {
    assert.deepEqual(ch.x_values, ch.run_id === independent ? [0, 1] : [0, 3]);
    assert.deepEqual(ch.y_values, [0, 8]);
    assert.deepEqual(ch.delta_values, []);
    assert.equal(ch.comparison_issue, "sweep_mismatch");
    assert.equal(ch.l2_error, null);
    assert.equal(ch.rms_error, null);
    assert.equal(ch.passed, null);
    assert.equal(ch.speedup_vs_baseline, null);
  }
  // An explicitly unswept reference can serve all refinement points.
  assert.deepEqual(compare([independent, base], independent).channels[1]?.delta_values, [0, 0]);
});

test("legacy sweep labels retain units when no separate unit was recorded", t => {
  const { record, compare } = fixture(t);
  for (const value of [10, null]) {
    const sample = (label: string) => record(10, {}, undefined, {
      sweep_param_name: "dt", sweep_param_numeric: value, sweep_param_value: label,
    });
    const base = sample("10 fs");
    const view = compare([base, sample("10 fs"), sample("10 ps")], base);
    assert.deepEqual(view.channels.map(ch => ch.delta_values), [[0], [0], []]);
    assert.equal(view.channels[2]?.comparison_issue, "sweep_mismatch");
  }
});

test("comparison pins the requested study and the frozen campaign membership", t => {
  const { store, record, scenarioId, spec, commit } = fixture(t);
  const shared = record(10);
  const other = store.createScenarioDraft({
    scenario_id: "other-study", title: "Other study", goal: "Keep runs independent",
    mode: "solver_headless", target: "fullmag-solver", profile: "fullmag-solver-cpu",
    evidence_tier: "legacy_compat", entrypoint_source: "# other\n",
    steps: [{ step_id: "s1", action: "Measure" }],
    assertions: [
      { assertion_id: "solver", step_id: "s1", kind: "solver.completed" },
      { assertion_id: "value", step_id: "s1", kind: "numeric.close",
        actual: { artifact: "observables.json", field: "field" }, reference: { field: "field" },
        expected_value: 10, atol: 1, rtol: 0, unit: "mT" },
    ],
  });
  const campaign = store.createComparisonCampaign(other.scenario_id, {
    target_commit: commit, variants: [{ variant_id: "other", label: "Other", enabled: true, spec }],
  });
  assert.throws(() => store.compareStudyResults({ scenarioId, campaignId: "absent" }), /kampanii/);
  assert.throws(() => store.compareStudyResults({ scenarioId, campaignId: campaign.campaign_id }), /kampanii/);
  assert.throws(() => store.compareStudyResults({ scenarioId, runIds: campaign.run_ids }), /uruchomienia/);
  assert.throws(() => store.compareStudyResults({
    scenarioId: other.scenario_id, campaignId: campaign.campaign_id, runIds: [shared],
  }), /uruchomienia/);
});

test("the queue distinguishes physical coordinates, variant identity and script origin even with identical labels", t => {
  const { store, scenarioId, spec, commit } = fixture(t);
  const first = {
    ...spec, variant_id: "r1", sweep_param_name: "dt", sweep_param_value: "10", sweep_param_numeric: 10,
    sweep_param_unit: "fs", effective_script_source: "user_override", effective_script_sha256: "a".repeat(64),
  } as const;
  const submit = (override: object) => store.enqueueRun({
    scenario_id: scenarioId, target_commit: commit, requested_solver_spec: { ...first, ...override },
  });
  const original = submit({});
  assert.equal(submit({ label: "Translated label" }).run.lab_run_id, original.run.lab_run_id);
  for (const change of [{ sweep_param_unit: "ps" }, { sweep_param_numeric: 20 }, { variant_id: "r2" },
    { effective_script_source: "auto_generated" }]) {
    assert.notEqual(canonicalSolverSpecHash(first), canonicalSolverSpecHash({ ...first, ...change } as typeof first));
    assert.equal(submit(change).reused, false);
  }
  const worker_id = "solver";
  const job = store.claimNextAttempt({
    worker_id, worker_type: "runner-solver", capabilities: ["python3", "cpu"], environment_ids: ["env-fullmag-solver"],
  })!;
  store.updateAttemptStage(job.attempt_id, {
    worker_id, lease_token: job.lease_token, lease_generation: job.lease_generation,
    stage_key: "execution", status: "running", target_commit: commit,
  });
  assert.equal(submit({}).run.lab_run_id, original.run.lab_run_id, "a checkout update must preserve the solver key");
});

test("different worst vector components cannot become scalar repeats, deltas or references", t => {
  const { record, compare, store, scenarioId } = fixture(t, { vector: true });
  const a = record([1.01, 1000]);
  const b = record([1, 1000.02]);
  const trends = store.getStudyCheckoutTrends({ scenarioId, metricKey: "field" });
  assert.equal(trends.series.length, 0);
  assert.equal(trends.excluded_attempt_count, 2);
  assert.equal(compare([a, b], a).baseline_run_id, null);
});

test("a diverged run cannot certify another channel or supply deltas and speedups", t => {
  const { record, compare } = fixture(t);
  const bad = record(8, {}, {}, undefined, "diverged");
  const good = record(8, {}, {});
  const result = compare([bad, good], bad);
  assert.equal(result.baseline_run_id, null);
  assert.equal(result.channels[1]?.passed, null);
  assert.equal(result.channels[1]?.speedup_vs_baseline, null);
  assert.deepEqual(result.channels[1]?.delta_values, []);
  const reversed = compare([good, bad], good);
  assert.equal(reversed.channels[1]?.passed, false);
  assert.deepEqual(reversed.channels[1]?.delta_values, []);
});

test("the selected field has an independent comparison even after a proven failure in another field", t => {
  const { record, compare } = fixture(t, { checkControl: true });
  const observations = (control: number) => ({
    control: { value: control, unit: "mT" }, unscored: { value: 3, unit: "mT" },
  });
  const base = record(10, observations(0));
  const candidate = record(10, observations(1), undefined, undefined, "failed");
  const channel = (metric: string) => compare([base, candidate], base, metric).channels[1]!;
  const field = channel("field");
  assert.equal(field.physics_verdict, "failed");
  assert.deepEqual(field.delta_values, [0]);
  assert.equal(field.tolerance_budget_pct, 0);
  assert.equal(field.passed, true);
  assert.equal(channel("control").passed, false);
  const unscored = channel("unscored");
  assert.deepEqual(unscored.delta_values, [0]);
  assert.equal(unscored.passed, null);
});

test("material sweeps and mislabeled axes do not produce an observed discretization order", t => {
  const { record, store, scenarioId } = fixture(t);
  for (const n of [4, 2, 1]) record(10 + n ** 2 / 10, {}, undefined, {
    sweep_param_name: "alpha", sweep_param_unit: "1", sweep_param_value: String(n), sweep_param_numeric: n,
  });
  const results = store.getStudyConvergence({ scenarioId, metricKey: "field" });
  assert.ok(results.series.every(s => s.observed_order_p === null && s.segment_orders.length === 0));
  assert.equal(store.getStudyCheckoutTrends({ scenarioId, metricKey: "field" }).series.length, 3);
  assert.deepEqual(store.getStudyCheckoutTrends({ scenarioId, metricKey: "not_found" }).series, []);
});

test("scalar deltas follow the selected run and keep assertion errors separate", (t) => {
  const { record, compare } = fixture(t);
  const a = record(8);
  const b = record(12);
  const view = compare([a, b], a);
  assert.deepEqual(view.channels.map(c => c.delta_values), [[0], [4]]);
  assert.equal(view.channels[1]?.max_abs_error, 4);
  assert.equal(view.channels[1]?.rel_l2_error, 0.5);
  assert.equal(view.channels[1]?.tolerance_budget_pct, 153.8);
  assert.equal(view.channels[1]?.passed, false);
  assert.equal(view.scalar_rows.find(r => r.metric_key === "field")?.values_by_run_id[b]?.abs_error, 2);
  assert.deepEqual(compare([a, b], b).channels.map(c => c.delta_values), [[-4], [0]]);
});

test("missing and incompatible scalars have no residual or passing comparison", (t) => {
  const { record, compare } = fixture(t);
  const a = record(8, { bias: { value: 1, unit: "T" } });
  const b = record(8, { bias: { value: 1, unit: "mT" } });
  const c = record(8);
  const result = compare([a, b, c], a, "bias");
  assert.deepEqual(result.channels.map(ch => ch.delta_values), [[0], [], []]);
  assert.deepEqual(result.channels.map(ch => ch.passed), [null, null, null]);
  assert.equal(compare([a, b, c], c, "bias").baseline_run_id, null);
  assert.equal(compare([a, b, c], a, "absent").baseline_run_id, null);
});

test("incompatible axes, units, non-overlap and missing curves never fall back to a scalar", (t) => {
  const { record, compare } = fixture(t);
  const a = record(8, {}, {});
  const same = record(8, {}, {});
  const others = [
    record(8, {}, { x_unit: "ns" }),
    record(8, {}, { x_key: "distance", x_label: "x" }),
    record(8, {}, { channels: { field: { unit: "T", values: [0, 8] } } }),
    record(8, {}, { x: [3, 4] }),
    record(8),
  ];
  const result = compare([a, same, ...others], a);
  assert.deepEqual(result.channels[1]?.delta_values, [0, 0]);
  assert.equal(result.channels[1]?.passed, true);
  for (const channel of result.channels.slice(2)) {
    assert.deepEqual(channel.delta_values, []);
    assert.deepEqual(channel.x_values, []);
    assert.equal(channel.max_abs_error, null);
    assert.equal(channel.l2_error, null);
    assert.equal(channel.rms_error, null);
    assert.equal(channel.passed, null);
    assert.equal(channel.speedup_vs_baseline, null);
  }
  assert.deepEqual(compare([a, others[4]!], others[4]!).channels[0]?.delta_values, []);
});

import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import test, { type TestContext } from "node:test";

import { TestLabStore } from "../dist/index.js";

function createTestStore(t: TestContext) {
  const artifactsDir = mkdtempSync(path.join(tmpdir(), "testlab-task2-"));
  const store = new TestLabStore({ dbPath: ":memory:", artifactsDir });
  t.after(() => {
    store.close();
    rmSync(artifactsDir, { recursive: true, force: true });
  });
  return { store, db: store["db"], artifactsDir };
}

test("createScenarioVersion inherits package_files from explicit base_version_id before applying entrypoint_source (B-01, RF-5)", (t) => {
  const { store } = createTestStore(t);

  const v1Detail = store.createScenarioDraft({
    scenario_id: "ui-inherit-base",
    title: "UI Smoke v1",
    goal: "Verify explicit base_version_id package inheritance",
    mode: "ui",
    ui_scope: "interface_only",
    target: "fullmag-control-room",
    profile: "fullmag-chromium",
    entrypoint_source: "// v1 spec\n",
    package_files: {
      "fixtures/seed_v1.py": "import fullmag as fm # v1\n",
      "fixtures/shared.json": "{\"v\":1}",
    },
    steps: [{ step_id: "s1", action: "Open app" }],
    assertions: [
      {
        assertion_id: "a1",
        step_id: "s1",
        kind: "ui.visible",
        locator: { test_id: "root" },
        expected: true,
      },
    ],
  });
  const v1Id = v1Detail.latest_version.version_id;

  // Create v2 with completely different package_files so latest_version != v1
  const v2Res = store.createScenarioVersion("ui-inherit-base", {
    title: "UI Smoke v2",
    goal: "Verify explicit base_version_id package inheritance",
    mode: "ui",
    ui_scope: "interface_only",
    target: "fullmag-control-room",
    profile: "fullmag-chromium",
    entrypoint_source: "// v2 spec\n",
    package_files: {
      "fixtures/seed_v2.py": "import fullmag as fm # v2\n",
    },
    steps: [{ step_id: "s1", action: "Open app" }],
    assertions: [
      {
        assertion_id: "a1",
        step_id: "s1",
        kind: "ui.visible",
        locator: { test_id: "root" },
        expected: true,
      },
    ],
  });
  assert.equal(v2Res.version.version_number, 2);

  // Create v3 branching from base_version_id = v1 with package_files: undefined and updated entrypoint_source
  const v3Res = store.createScenarioVersion("ui-inherit-base", {
    base_version_id: v1Id,
    title: "UI Smoke v3 from v1",
    goal: "Verify explicit base_version_id package inheritance",
    mode: "ui",
    ui_scope: "interface_only",
    target: "fullmag-control-room",
    profile: "fullmag-chromium",
    entrypoint_source: "// v3 updated entrypoint\n",
    package_files: undefined,
    steps: [{ step_id: "s1", action: "Open app" }],
    assertions: [
      {
        assertion_id: "a1",
        step_id: "s1",
        kind: "ui.visible",
        locator: { test_id: "root" },
        expected: true,
      },
    ],
  });

  const v3Bundle = store.readPackageBundle(v3Res.version.package_sha256);
  assert.ok(v3Bundle);
  assert.equal(v3Bundle.files["scenario.spec.ts"], "// v3 updated entrypoint\n");
  assert.equal(v3Bundle.files["fixtures/seed_v1.py"], "import fullmag as fm # v1\n");
  assert.equal(v3Bundle.files["fixtures/shared.json"], "{\"v\":1}");
  assert.equal(v3Bundle.files["fixtures/seed_v2.py"], undefined);

  // Unknown base_version_id must fail closed
  assert.throws(
    () =>
      store.createScenarioVersion("ui-inherit-base", {
        base_version_id: "ui-inherit-base@v999",
        title: "Invalid base",
        goal: "Must fail closed",
        mode: "ui",
        ui_scope: "interface_only",
        package_files: undefined,
        steps: [{ step_id: "s1", action: "Open app" }],
        assertions: [
          {
            assertion_id: "a1",
            step_id: "s1",
            kind: "ui.visible",
            locator: { test_id: "root" },
            expected: true,
          },
        ],
      }),
    /wersji bazowej/i,
  );
});

test("compareStudyResults resolves GPU device and model when run.device or attempt.confirmed_gpu_model is present without resolved_solver_spec (B-04)", (t) => {
  const { store, db } = createTestStore(t);

  store.createScenarioDraft({
    scenario_id: "gpu-device-study",
    title: "GPU Device Resolution",
    goal: "Ensure GPU variants are never mislabeled CPU",
    mode: "solver_headless",
    target: "fullmag-solver",
    profile: "fullmag-solver-gpu",
    evidence_tier: "legacy_compat",
    entrypoint_source: "# study\n",
    steps: [{ step_id: "s1", action: "Solve" }],
    assertions: [
      { assertion_id: "ok", step_id: "s1", kind: "solver.completed" },
      {
        assertion_id: "mx",
        step_id: "s1",
        kind: "numeric.close",
        actual: { artifact: "observables.json", field: "mx_final" },
        reference: { field: "mx_final" },
        expected_value: 0.8,
        atol: 1e-3,
        rtol: 1e-3,
        unit: "1",
      },
    ],
  });

  const gpuSpec = {
    engine: "fullmag" as const,
    discretization: "fdm" as const,
    device: "gpu" as const,
    precision: "double" as const,
  };
  const { run } = store.enqueueRun({
    scenario_id: "gpu-device-study",
    environment_id: "env-fullmag-solver-gpu",
    requested_solver_spec: gpuSpec,
    target_commit: "a".repeat(40),
    force_rerun: true,
  });
  const attemptId = run.attempts[0]!.attempt_id;

  // Simulate historical GPU run where resolved_solver_spec_json is NULL, lab_runs.device is NULL,
  // but run_attempts recorded confirmed_gpu_model and VRAM telemetry.
  db.prepare(
    `UPDATE lab_runs
        SET status = 'completed', verdict = 'passed', device = NULL, resolved_solver_spec_json = NULL
      WHERE lab_run_id = ?`,
  ).run(run.lab_run_id);
  db.prepare(
    `UPDATE run_attempts
        SET status = 'completed', execution_status = 'completed', fidelity_status = 'verified',
            physics_verdict = 'passed', verdict = 'passed', device = NULL,
            resolved_solver_spec_json = NULL, confirmed_gpu_model = 'NVIDIA GeForce RTX 3080'
      WHERE attempt_id = ?`,
  ).run(attemptId);
  db.prepare(
    `INSERT INTO attempt_telemetry_summary (attempt_id, requested_profile, vram_peak_bytes, recorded_at)
     VALUES (?, 'fullmag-solver-gpu', 1410000000, ?)`,
  ).run(attemptId, new Date().toISOString());

  const comparison = store.compareStudyResults({
    scenarioId: "gpu-device-study",
    runIds: [run.lab_run_id],
  });
  assert.equal(comparison.channels.length, 1);
  assert.equal(comparison.channels[0]?.device, "gpu");
  assert.equal(comparison.channels[0]?.gpu_model, "NVIDIA GeForce RTX 3080");
});

test("regression summary, regression matrix and freshness exclude MuMax3 Oracle runs and group by (variant_id, resolved_lane) (B-05)", (t) => {
  const { store, db } = createTestStore(t);

  store.createScenarioDraft({
    scenario_id: "mx3-demagcube-reg",
    title: "DemagCube Parity",
    goal: "Exclude MuMax3 Oracle from Fullmag regression detection",
    mode: "solver_headless",
    target: "fullmag-solver",
    profile: "fullmag-solver-gpu",
    test_level: "physics_validation",
    product_area: "fem",
    evidence_tier: "runtime_solver",
    execution_adapter: "fullmag_solver",
    source_kind: "mx3",
    entrypoint_source: "# study\n",
    package_files: { "reference.mx3": "Relax()\n" },
    steps: [{ step_id: "s1", action: "Solve" }],
    assertions: [
      { assertion_id: "ok", step_id: "s1", kind: "solver.completed" },
      {
        assertion_id: "mx",
        step_id: "s1",
        kind: "numeric.close",
        actual: { artifact: "observables.json", field: "mx_final" },
        reference: { field: "mx_final" },
        expected_value: 0.8,
        atol: 1e-3,
        rtol: 1e-3,
        unit: "1",
      },
    ],
  });

  const commitA = "1".repeat(40);
  const commitB = "2".repeat(40);

  const insertCompletedRun = (opts: {
    commit: string;
    verdict: "passed" | "failed";
    engine: "fullmag" | "mumax3";
    variantId: string;
    lane: "fdm_cpu" | "fdm_gpu" | "fem_cpu" | "fem_gpu" | null;
    createdAt: string;
  }) => {
    const reqSpec = {
      engine: opts.engine,
      discretization: opts.lane?.startsWith("fem") ? ("fem" as const) : ("fdm" as const),
      device: opts.lane?.endsWith("gpu") || opts.engine === "mumax3" ? ("gpu" as const) : ("cpu" as const),
      precision: opts.engine === "mumax3" ? ("single" as const) : ("double" as const),
      variant_id: opts.variantId,
    };
    const { run } = store.enqueueRun({
      scenario_id: "mx3-demagcube-reg",
      environment_id: opts.engine === "mumax3" ? "env-mumax3-oracle" : "env-fullmag-solver-gpu",
      requested_profile: opts.engine === "mumax3" ? "mumax3-cuda" : "fullmag-solver-gpu",
      requested_solver_spec: reqSpec,
      target_commit: opts.commit,
      force_rerun: true,
    });
    db.prepare(
      `UPDATE lab_runs
          SET status = 'completed', verdict = ?, solver_engine = ?,
              requested_ref = 'master', target_checkout = 'master',
              executed_commit_sha = ?, resolved_lane = ?,
              target_dirty = 0, commit_mismatch = 0,
              requested_solver_spec_json = ?, resolved_solver_spec_json = ?,
              created_at = ?, updated_at = ?
        WHERE lab_run_id = ?`,
    ).run(
      opts.verdict,
      opts.engine,
      opts.commit,
      opts.lane,
      JSON.stringify(reqSpec),
      JSON.stringify(reqSpec),
      opts.createdAt,
      opts.createdAt,
      run.lab_run_id,
    );
    return run.lab_run_id;
  };

  // On commitA: both Fullmag lanes pass
  insertCompletedRun({
    commit: commitA,
    verdict: "passed",
    engine: "fullmag",
    variantId: "fdm-cpu-fp64",
    lane: "fdm_cpu",
    createdAt: "2026-12-10T10:00:00.000Z",
  });
  const femPassA = insertCompletedRun({
    commit: commitA,
    verdict: "passed",
    engine: "fullmag",
    variantId: "fem-gpu-robin",
    lane: "fem_gpu",
    createdAt: "2026-12-10T10:01:00.000Z",
  });

  // On commitB: fem-gpu-robin FAILS first, then fdm-cpu-fp64 PASSES, and MuMax3 Oracle PASSES last!
  const femFailB = insertCompletedRun({
    commit: commitB,
    verdict: "failed",
    engine: "fullmag",
    variantId: "fem-gpu-robin",
    lane: "fem_gpu",
    createdAt: "2026-12-11T10:00:00.000Z",
  });
  insertCompletedRun({
    commit: commitB,
    verdict: "passed",
    engine: "fullmag",
    variantId: "fdm-cpu-fp64",
    lane: "fdm_cpu",
    createdAt: "2026-12-11T10:01:00.000Z",
  });
  insertCompletedRun({
    commit: commitB,
    verdict: "passed",
    engine: "mumax3",
    variantId: "mumax3-oracle",
    lane: null,
    createdAt: "2026-12-11T10:02:00.000Z",
  });

  // 1) Regression summary must detect the fem-gpu-robin regression (commitA -> commitB),
  //    never masked by the later fdm-cpu-fp64 PASS or MuMax3 Oracle PASS on commitB!
  const summary = store.getScenarioRegressionSummary("mx3-demagcube-reg");
  assert.equal(summary.state, "regressed");
  assert.equal(summary.first_failure?.lab_run_id, femFailB);
  assert.equal(summary.last_comparable_pass?.lab_run_id, femPassA);
  assert.notEqual(
    summary.first_failure?.executed_commit_sha,
    summary.last_comparable_pass?.executed_commit_sha,
  );

  // 2) Regression matrix cell for commitB must NOT be overwritten as "passed" by MuMax3 Oracle or sibling lane!
  const matrix = store.getRegressionMatrix({ branch: "master" });
  const row = matrix.rows.find((r) => r.scenario_id === "mx3-demagcube-reg");
  assert.ok(row);
  assert.equal(row.cells[commitB]?.verdict, "failed");
  assert.equal(row.cells[commitB]?.lab_run_id, femFailB);
});

test("getScenarioRegressionSummary scopes opened tracks to current head version/branch/commit so old @v1 or branch failures never override passing @v2 head (Fix Round 1)", (t) => {
  const { store, db } = createTestStore(t);

  const v1Detail = store.createScenarioDraft({
    scenario_id: "head-scope-reg",
    title: "Head Scope Regression v1",
    goal: "Ensure superseded @v1 or unmerged branch failures do not poison passing @v2 head",
    mode: "solver_headless",
    target: "fullmag-solver",
    profile: "fullmag-solver-gpu",
    test_level: "physics_validation",
    product_area: "fdm",
    evidence_tier: "runtime_solver",
    execution_adapter: "fullmag_solver",
    entrypoint_source: "# v1 broken script\n",
    steps: [{ step_id: "s1", action: "Solve" }],
    assertions: [
      { assertion_id: "ok", step_id: "s1", kind: "solver.completed" },
      {
        assertion_id: "mx",
        step_id: "s1",
        kind: "numeric.close",
        actual: { artifact: "observables.json", field: "mx_final" },
        reference: { field: "mx_final" },
        expected_value: 0.8,
        atol: 1e-3,
        rtol: 1e-3,
        unit: "1",
      },
    ],
  });
  const v1Id = v1Detail.latest_version.version_id;

  const v2Res = store.createScenarioVersion("head-scope-reg", {
    title: "Head Scope Regression v2",
    goal: "Ensure superseded @v1 or unmerged branch failures do not poison passing @v2 head",
    mode: "solver_headless",
    target: "fullmag-solver",
    profile: "fullmag-solver-gpu",
    entrypoint_source: "# v2 fixed script\n",
    steps: [{ step_id: "s1", action: "Solve" }],
    assertions: v1Detail.latest_version.manifest.assertions,
  });
  const v2Id = v2Res.version.version_id;

  const commit1 = "a".repeat(40);
  const commit2 = "b".repeat(40);
  const commit3 = "c".repeat(40);

  const insertRun = (opts: {
    versionId: string;
    commit: string;
    branch: string;
    verdict: "passed" | "failed";
    variantId: string;
    lane: "fdm_cpu" | "fdm_gpu";
    scriptSha: string;
    createdAt: string;
  }) => {
    const reqSpec = {
      engine: "fullmag" as const,
      discretization: "fdm" as const,
      device: opts.lane === "fdm_gpu" ? ("gpu" as const) : ("cpu" as const),
      precision: "double" as const,
      variant_id: opts.variantId,
      effective_script_sha256: opts.scriptSha,
    };
    const resSpec = {
      ...reqSpec,
      script_sha256: opts.scriptSha,
    };
    const { run } = store.enqueueRun({
      scenario_id: "head-scope-reg",
      version_id: opts.versionId,
      environment_id: "env-fullmag-solver-gpu",
      requested_profile: "fullmag-solver-gpu",
      requested_solver_spec: reqSpec,
      target_commit: opts.commit,
      force_rerun: true,
    });
    db.prepare(
      `UPDATE lab_runs
          SET status = 'completed', verdict = ?, solver_engine = 'fullmag',
              version_id = ?, requested_ref = ?, target_checkout = ?,
              executed_commit_sha = ?, resolved_lane = ?,
              target_dirty = 0, commit_mismatch = 0,
              requested_solver_spec_json = ?, resolved_solver_spec_json = ?,
              created_at = ?, updated_at = ?
        WHERE lab_run_id = ?`,
    ).run(
      opts.verdict,
      opts.versionId,
      opts.branch,
      opts.branch,
      opts.commit,
      opts.lane,
      JSON.stringify(reqSpec),
      JSON.stringify(resSpec),
      opts.createdAt,
      opts.createdAt,
      run.lab_run_id,
    );
    return run.lab_run_id;
  };

  // Historical failures: @v1 failed with old scriptSha, abandoned variant failed on commit1,
  // and unmerged feature branch failed on commit2
  insertRun({
    versionId: v1Id,
    commit: commit1,
    branch: "master",
    verdict: "failed",
    variantId: "fdm-cpu-fp64",
    lane: "fdm_cpu",
    scriptSha: "1".repeat(64),
    createdAt: "2026-12-10T09:00:00.000Z",
  });
  insertRun({
    versionId: v1Id,
    commit: commit1,
    branch: "master",
    verdict: "failed",
    variantId: "abandoned-variant",
    lane: "fdm_gpu",
    scriptSha: "1".repeat(64),
    createdAt: "2026-12-10T09:05:00.000Z",
  });
  insertRun({
    versionId: v2Id,
    commit: commit2,
    branch: "feat/unmerged-experiment",
    verdict: "failed",
    variantId: "fdm-cpu-fp64",
    lane: "fdm_cpu",
    scriptSha: "2".repeat(64),
    createdAt: "2026-12-11T09:00:00.000Z",
  });

  // Current @v2 head on master (commit3): all active variants PASS!
  const headPass = insertRun({
    versionId: v2Id,
    commit: commit3,
    branch: "master",
    verdict: "passed",
    variantId: "fdm-cpu-fp64",
    lane: "fdm_cpu",
    scriptSha: "2".repeat(64),
    createdAt: "2026-12-12T09:00:00.000Z",
  });
  const headGpuPass = insertRun({
    versionId: v2Id,
    commit: commit3,
    branch: "master",
    verdict: "passed",
    variantId: "fdm-gpu-fp64",
    lane: "fdm_gpu",
    scriptSha: "2".repeat(64),
    createdAt: "2026-12-12T09:01:00.000Z",
  });

  const summary = store.getScenarioRegressionSummary("head-scope-reg");
  assert.equal(summary.state, "passing");
  assert.equal(summary.latest_run?.lab_run_id, headGpuPass);
  assert.equal(summary.first_failure, null);
  assert.ok(headPass);
});

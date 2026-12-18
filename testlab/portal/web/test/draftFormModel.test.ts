import assert from "node:assert/strict";
import { describe, it } from "node:test";

import {
  validateScenarioDraftInput,
  type EnvironmentRecord,
  type ScenarioRecord,
  type ScenarioVersionRecord,
} from "@testlab/contracts";
import {
  buildDraftPayloadFromForm,
  createDefaultAssertionRow,
  createNeutralDraftState,
  formStateFromVersion,
  removeDraftStep,
  resolveCompatibleEnvironment,
  resolvePreferredEnvironmentId,
  updateDraftStep,
  upsertScenarioRecord,
} from "../src/model/draftFormModel.ts";

describe("draftFormModel", () => {
  it("produces a valid testlab/v1 solver_headless payload without ui_scope and uses result_summary.json", () => {
    const state = createNeutralDraftState("solver_headless");
    const payload = buildDraftPayloadFromForm(state);
    assert.equal("ui_scope" in payload, false);
    const numericAssertion = payload.assertions.find((a) => a.kind === "numeric.close");
    assert.ok(numericAssertion && numericAssertion.kind === "numeric.close");
    assert.equal(numericAssertion.actual.artifact, "result_summary.json");
    assert.equal(
      createDefaultAssertionRow("numeric.close", 1).actualArtifact,
      "result_summary.json",
    );
    const validation = validateScenarioDraftInput(payload);
    assert.equal(validation.ok, true, JSON.stringify(validation.errors));
  });

  it("produces valid testlab/v1 payloads for ui interface_only and interface_and_solver", () => {
    for (const scope of ["interface_only", "interface_and_solver"] as const) {
      const state = createNeutralDraftState("ui", scope);
      const payload = buildDraftPayloadFromForm(state);
      assert.equal(payload.mode, "ui");
      assert.equal(payload.ui_scope, scope);
      const validation = validateScenarioDraftInput(payload);
      assert.equal(validation.ok, true, JSON.stringify(validation.errors));
    }
  });

  it("syncs assertion step_id references when a step_id is renamed", () => {
    const base = createNeutralDraftState("solver_headless");
    const multiStep = {
      ...base,
      steps: [
        ...base.steps,
        { step_id: "s2", action: "Porównaj wynik liczbowy ze wzorcem." },
      ],
      assertions: [
        createDefaultAssertionRow("solver.completed", 1, "s1"),
        createDefaultAssertionRow("numeric.close", 2, "s2"),
      ],
    };

    // Direct rename of s1 updates only assertions pointing to s1.
    const renamedDirect = updateDraftStep(multiStep, 0, { step_id: "run_solver" });
    assert.equal(renamedDirect.steps[0]?.step_id, "run_solver");
    assert.equal(renamedDirect.assertions[0]?.step_id, "run_solver");
    assert.equal(renamedDirect.assertions[1]?.step_id, "s2");

    // Character-by-character rename through an empty string keeps references synced.
    const cleared = updateDraftStep(renamedDirect, 1, { step_id: "" });
    assert.equal(cleared.assertions[1]?.step_id, "");
    const retyped = updateDraftStep(cleared, 1, { step_id: "verify_metrics" });
    assert.equal(retyped.assertions[0]?.step_id, "run_solver");
    assert.equal(retyped.assertions[1]?.step_id, "verify_metrics");

    const payload = buildDraftPayloadFromForm(retyped);
    const validation = validateScenarioDraftInput(payload);
    assert.equal(validation.ok, true, JSON.stringify(validation.errors));
  });

  it("does not steal assertions from another step when duplicate step_ids exist temporarily", () => {
    const base = createNeutralDraftState("solver_headless");
    const duplicateIds = {
      ...base,
      steps: [
        { step_id: "s1", action: "Krok 1" },
        { step_id: "s1", action: "Krok 2" },
      ],
      assertions: [
        createDefaultAssertionRow("solver.completed", 1, "s1"),
        createDefaultAssertionRow("numeric.close", 2, "s1"),
      ],
    };

    const resolved = updateDraftStep(duplicateIds, 1, { step_id: "s2" });
    assert.equal(resolved.steps[0]?.step_id, "s1");
    assert.equal(resolved.steps[1]?.step_id, "s2");
    assert.equal(resolved.assertions[0]?.step_id, "s1");
    assert.equal(resolved.assertions[1]?.step_id, "s1");

    const payload = buildDraftPayloadFromForm(resolved);
    const validation = validateScenarioDraftInput(payload);
    assert.equal(validation.ok, true, JSON.stringify(validation.errors));
  });

  it("rebinds orphaned assertions to the first remaining step when a step is removed", () => {
    const base = createNeutralDraftState("solver_headless");
    const twoSteps = {
      ...base,
      steps: [
        { step_id: "prepare", action: "Uruchom solver" },
        { step_id: "check", action: "Sprawdź wynik" },
      ],
      assertions: [
        createDefaultAssertionRow("solver.completed", 1, "prepare"),
        createDefaultAssertionRow("numeric.close", 2, "check"),
      ],
    };

    const afterRemove = removeDraftStep(twoSteps, 1);
    assert.equal(afterRemove.steps.length, 1);
    assert.equal(afterRemove.assertions[0]?.step_id, "prepare");
    assert.equal(afterRemove.assertions[1]?.step_id, "prepare");

    const payload = buildDraftPayloadFromForm(afterRemove);
    const validation = validateScenarioDraftInput(payload);
    assert.equal(validation.ok, true, JSON.stringify(validation.errors));
  });

  it("upserts saved scenarios to the front without duplicates for immediate selection stability", () => {
    const makeScenario = (id: string, title: string): ScenarioRecord => ({
      scenario_id: id,
      title,
      goal: "Test goal",
      author: "operator",
      mode: "solver_headless",
      ui_scope: null,
      status: "draft",
      active_version_id: null,
      latest_version_id: `${id}@v1`,
      latest_version_number: 1,
      layout: {
        directory: `<backend>/tests/${id}`,
        manifest_path: `<backend>/tests/${id}/scenario.yaml`,
        entrypoint_path: `<backend>/tests/${id}/scenario.py`,
        entrypoint_filename: "scenario.py",
        fixtures_dir: `<backend>/tests/${id}/fixtures`,
        runner_service: "runner-solver",
      },
      created_at: "2026-12-04T00:00:00.000Z",
      updated_at: "2026-12-04T00:00:00.000Z",
    });

    const initial = [makeScenario("old-1", "Old 1"), makeScenario("old-2", "Old 2")];
    const newlyCreated = makeScenario("fresh-1", "Fresh 1");
    const afterInsert = upsertScenarioRecord(initial, newlyCreated);
    assert.deepEqual(
      afterInsert.map((s) => s.scenario_id),
      ["fresh-1", "old-1", "old-2"],
    );

    const updatedOld = makeScenario("old-2", "Old 2 v2");
    const afterUpdate = upsertScenarioRecord(afterInsert, updatedOld);
    assert.deepEqual(
      afterUpdate.map((s) => s.scenario_id),
      ["old-2", "fresh-1", "old-1"],
    );
    assert.equal(afterUpdate[0]?.title, "Old 2 v2");
  });

  it("picks an environment matching the active mode on initial load instead of alphabetical first", () => {
    const makeEnv = (id: string, modes: readonly ("solver_headless" | "ui")[]): EnvironmentRecord => ({
      environment_id: id,
      name: id,
      kind: modes.includes("ui") ? "combined" : "solver",
      supported_modes: modes,
      capabilities: [],
      target_key: id,
      default_profile: "default",
      target_url: null,
      hardware_profile: { cpu_cores: 4, ram_gib: 16, gpu_available: false, gpu_label: null },
      status: "online",
      created_at: "2026-12-04T00:00:00.000Z",
      updated_at: "2026-12-04T00:00:00.000Z",
    });

    // Alphabetical DB order: env-app-ui comes before env-solver-cpu.
    const envs = [
      makeEnv("env-app-ui", ["ui"]),
      makeEnv("env-solver-cpu", ["solver_headless"]),
      makeEnv("env-solver-gpu", ["solver_headless"]),
    ];

    assert.equal(resolvePreferredEnvironmentId(envs, "solver_headless", ""), "env-solver-cpu");
    assert.equal(resolvePreferredEnvironmentId(envs, "ui", ""), "env-app-ui");
    assert.equal(
      resolvePreferredEnvironmentId(envs, "solver_headless", "env-solver-gpu"),
      "env-solver-gpu",
    );
  });

  it("preserves pinned inputs, numeric ui.value.expected, and absent optional fields when editing only title", () => {
    const inputSha = "a".repeat(64);
    const baseVersion: ScenarioVersionRecord = {
      version_id: "ui-title-preserve@v1",
      scenario_id: "ui-title-preserve",
      version_number: 1,
      schema_version: "testlab/v1",
      mode: "ui",
      ui_scope: "interface_and_solver",
      entrypoint: "scenario.spec.ts",
      target: "application-ui",
      profile: "chromium-headless",
      timeout_s: 90,
      goal: "Verify title-only version edit preserves inputs, types, and omitted optional fields.",
      manifest: {
        schema_version: "testlab/v1",
        scenario_id: "ui-title-preserve",
        title: "Original title",
        goal: "Verify title-only version edit preserves inputs, types, and omitted optional fields.",
        mode: "ui",
        ui_scope: "interface_and_solver",
        entrypoint: "scenario.spec.ts",
        target: "application-ui",
        profile: "chromium-headless",
        timeout_s: 90,
        inputs: [
          {
            input_id: "cfg",
            path: "fixtures/config.json",
            sha256: inputSha,
            source: "fixture",
          },
        ],
        steps: [{ step_id: "s1", action: "Open app and run calculation." }],
        assertions: [
          {
            assertion_id: "a1",
            step_id: "s1",
            kind: "ui.value",
            locator: { test_id: "numeric-input" },
            expected: 42,
          },
          {
            assertion_id: "a2",
            step_id: "s1",
            kind: "solver.completed",
          },
        ],
      },
      manifest_yaml: "",
      layout: {
        directory: "<frontend>/tests/ui-title-preserve",
        manifest_path: "<frontend>/tests/ui-title-preserve/scenario.yaml",
        entrypoint_path: "<frontend>/tests/ui-title-preserve/scenario.spec.ts",
        entrypoint_filename: "scenario.spec.ts",
        fixtures_dir: "<frontend>/tests/ui-title-preserve/fixtures",
        runner_service: "runner-ui",
      },
      source_commit: null,
      package_sha256: "b".repeat(64),
      package_files: ["scenario.yaml"],
      authoring_session_id: null,
      qualification_status: "draft",
      created_by: "operator",
      created_at: "2026-12-04T00:00:00.000Z",
    };

    const formState = formStateFromVersion(baseVersion, "operator");
    const edited = { ...formState, title: "Updated title only" };
    const payload = buildDraftPayloadFromForm(edited);
    const validated = validateScenarioDraftInput(payload);

    assert.equal(validated.ok, true, JSON.stringify(validated.errors));
    assert.equal(validated.manifest!.title, "Updated title only");
    assert.deepEqual(validated.manifest!.inputs, baseVersion.manifest.inputs);
    assert.deepEqual(validated.manifest!.steps, baseVersion.manifest.steps);
    assert.deepEqual(validated.manifest!.assertions, baseVersion.manifest.assertions);
    const valAssertion = validated.manifest!.assertions.find((a) => a.assertion_id === "a1");
    assert.ok(valAssertion && valAssertion.kind === "ui.value");
    assert.equal(typeof valAssertion.expected, "number");
    assert.equal(valAssertion.expected, 42);
    const solverAssertion = validated.manifest!.assertions.find((a) => a.assertion_id === "a2");
    assert.ok(solverAssertion && solverAssertion.kind === "solver.completed");
    assert.equal("expected_profile" in solverAssertion, false);
  });

  it("never binds a GPU profile to a CPU-only environment", () => {
    const cpuEnv: EnvironmentRecord = {
      environment_id: "env-solver-cpu",
      name: "CPU",
      kind: "solver",
      supported_modes: ["solver_headless"],
      capabilities: ["python3", "cpu"],
      target_key: "solver-runtime-cpu",
      default_profile: "solver-cpu-default",
      target_url: null,
      hardware_profile: { cpu_cores: 8, ram_gib: 32, gpu_available: false, gpu_label: null },
      status: "online",
      created_at: "2026-12-04T00:00:00.000Z",
      updated_at: "2026-12-04T00:00:00.000Z",
    };
    const gpuEnv: EnvironmentRecord = {
      ...cpuEnv,
      environment_id: "env-solver-gpu",
      name: "GPU",
      capabilities: ["python3", "cpu", "gpu"],
      target_key: "solver-runtime-gpu",
      default_profile: "solver-gpu-default",
      hardware_profile: { cpu_cores: 8, ram_gib: 32, gpu_available: true, gpu_label: "CUDA" },
    };

    assert.equal(
      resolveCompatibleEnvironment([cpuEnv], "solver_headless", "solver-gpu-default", "env-solver-cpu"),
      null,
    );
    assert.equal(
      resolveCompatibleEnvironment([cpuEnv, gpuEnv], "solver_headless", "solver-gpu-default", "env-solver-cpu")
        ?.environment_id,
      "env-solver-gpu",
    );
  });

  it("switches from neutral UI environment to target-matching Fullmag environment when scenario target_key matches", () => {
    const neutralUiEnv: EnvironmentRecord = {
      environment_id: "env-app-ui",
      name: "Aplikacja UI + Solver (neutralna)",
      kind: "app_ui",
      supported_modes: ["ui"],
      capabilities: ["playwright", "chromium"],
      target_key: "application-ui",
      default_profile: "ui-chromium-default",
      target_url: "http://target-app.internal:8080",
      hardware_profile: { cpu_cores: 4, ram_gib: 8, gpu_available: false, gpu_label: null },
      status: "online",
      created_at: "2026-12-04T00:00:00.000Z",
      updated_at: "2026-12-04T00:00:00.000Z",
    };
    const fullmagUiEnv: EnvironmentRecord = {
      ...neutralUiEnv,
      environment_id: "env-fullmag-ui",
      name: "Fullmag Control Room (UI)",
      capabilities: ["playwright", "chromium", "fullmag-checkout-provision"],
      target_key: "fullmag-control-room",
      default_profile: "fullmag-chromium",
      target_url: null,
    };

    assert.equal(
      resolveCompatibleEnvironment(
        [neutralUiEnv, fullmagUiEnv],
        "ui",
        "fullmag-chromium",
        "env-app-ui",
        "fullmag-control-room",
      )?.environment_id,
      "env-fullmag-ui",
    );
    assert.equal(
      resolveCompatibleEnvironment(
        [neutralUiEnv, fullmagUiEnv],
        "ui",
        "ui-chromium-default",
        "env-fullmag-ui",
        "application-ui",
      )?.environment_id,
      "env-app-ui",
    );
  });

  it("preserves base_version_id, v4 assertion metadata (tolerance_profile, norm, apply_on_sweep, vector expected_value), and all 7 new physics assertion kinds", () => {
    const v4Assertions: ScenarioVersionRecord["manifest"]["assertions"] = [
      {
        assertion_id: "solver_done",
        step_id: "s1",
        kind: "solver.completed",
      },
      {
        assertion_id: "num_vec",
        step_id: "s1",
        kind: "numeric.close",
        actual: { artifact: "observables.json", field: "m_final_vec" },
        reference: { field: "m_final_vec" },
        expected_value: [0.8, 0.6, 0.0],
        norm: "l2",
        tolerance_profile: "same_disc_fp64_cpu_gpu",
        apply_on_sweep: "finest_only",
        unit: "1",
        atol: 1e-11,
        rtol: 1e-10,
      },
      {
        assertion_id: "par_sweep",
        step_id: "s1",
        kind: "parity.close",
        actual: { artifact: "observables.json", field: "mx_final" },
        baseline: { source: "oracle_mumax3", field: "mx_final" },
        norm: "linf",
        tolerance_profile: "fdm_vs_mumax3_fp32",
        apply_on_sweep: "finest_only",
        unit: "1",
        atol: 5e-4,
        rtol: 1e-3,
      },
      {
        assertion_id: "ser_1",
        kind: "series.close",
        metric: "mx",
        unit: "1",
        baseline_source: "oracle_mumax3",
        max_rel_l2: 0.01,
        max_linf: 0.02,
        tolerance_profile: "fdm_vs_mumax3_fp32",
        apply_on_sweep: "all",
      },
      {
        assertion_id: "f3d_1",
        kind: "field3d.close",
        quantity: "m",
        baseline_source: "oracle_mumax3",
        invariance: "collective_shift",
        max_rel_l2_interior: 0.015,
        max_core_shift_nm: 1.5,
      },
      {
        assertion_id: "conv_1",
        kind: "convergence.order",
        metric: "mx_final",
        min_order_p: 1.8,
        min_r2: 0.98,
        require_monotonic_tail: true,
      },
      {
        assertion_id: "spec_1",
        kind: "spectrum.peaks",
        artifact: "spectrum.json",
        expected_peaks_ghz: [9.45, 14.2],
        max_freq_err_ghz: 0.08,
      },
      {
        assertion_id: "hyst_1",
        kind: "hysteresis.metrics",
        artifact: "hysteresis.json",
        hc_expected_t: 0.045,
        hc_atol_t: 0.002,
        mr_expected: 0.92,
        mr_atol: 0.01,
      },
      {
        assertion_id: "stoch_1",
        kind: "stochastic.ensemble",
        artifact: "observables.json",
        confidence_level: 0.99,
        mean_expected: 0.0,
        mean_atol: 0.02,
      },
      {
        assertion_id: "perf_1",
        kind: "perf.regression",
        ms_per_step_max_ratio: 1.2,
        require_same_gpu_uuid: true,
      },
    ];

    const v4Version: ScenarioVersionRecord = {
      version_id: "v4-physics-preserve@v3",
      scenario_id: "v4-physics-preserve",
      version_number: 3,
      schema_version: "testlab/v1",
      mode: "solver_headless",
      ui_scope: null,
      entrypoint: "scenario.py",
      target: "fullmag-solver",
      profile: "fullmag-solver-gpu",
      timeout_s: 300,
      goal: "Verify v4 physics assertions survive DraftFormState round-trip unchanged.",
      manifest: {
        schema_version: "testlab/v1",
        scenario_id: "v4-physics-preserve",
        title: "v4 Physics Study",
        goal: "Verify v4 physics assertions survive DraftFormState round-trip unchanged.",
        mode: "solver_headless",
        entrypoint: "scenario.py",
        target: "fullmag-solver",
        profile: "fullmag-solver-gpu",
        timeout_s: 300,
        inputs: [],
        steps: [{ step_id: "s1", action: "Run study" }],
        assertions: v4Assertions,
      },
      manifest_yaml: "",
      layout: {
        directory: "<backend>/tests/v4-physics-preserve",
        manifest_path: "<backend>/tests/v4-physics-preserve/scenario.yaml",
        entrypoint_path: "<backend>/tests/v4-physics-preserve/scenario.py",
        entrypoint_filename: "scenario.py",
        fixtures_dir: "<backend>/tests/v4-physics-preserve/fixtures",
        runner_service: "runner-solver",
      },
      source_commit: null,
      package_sha256: "c".repeat(64),
      package_files: ["scenario.yaml", "scenario.py"],
      authoring_session_id: null,
      qualification_status: "draft",
      test_level: "physics_validation",
      purposes: ["parity"],
      product_area: "fem",
      evidence_tier: "runtime_solver",
      execution_adapter: "fullmag_solver",
      requested_lane: "fem_gpu",
      repo_suite_key: null,
      watch_paths: ["crates/fullmag-fem/**"],
      created_by: "operator",
      created_at: "2026-12-12T00:00:00.000Z",
    };

    const formState = formStateFromVersion(v4Version, "operator", {
      "scenario.py": "import fullmag as fm\n",
      "reference.mx3": "Relax()\n",
    });
    const payload = buildDraftPayloadFromForm({ ...formState, title: "v4 Physics Study (edited)" });
    assert.equal(payload.base_version_id, "v4-physics-preserve@v3");
    assert.deepEqual(payload.assertions, v4Assertions);

    const validated = validateScenarioDraftInput(payload);
    assert.equal(validated.ok, true, JSON.stringify(validated.errors));
  });

  it("uses realistic multi-minute/hour default timeouts and validates 72-hour scenarios", () => {
    assert.equal(createNeutralDraftState("solver_headless").timeout_s, "3600");
    assert.equal(createNeutralDraftState("ui", "interface_and_solver").timeout_s, "1800");
    assert.equal(createNeutralDraftState("ui", "interface_only").timeout_s, "300");

    const state72h = { ...createNeutralDraftState("solver_headless"), timeout_s: "259200" };
    const payload = buildDraftPayloadFromForm(state72h);
    assert.equal(payload.timeout_s, 259_200);
    const validation = validateScenarioDraftInput(payload);
    assert.equal(validation.ok, true, JSON.stringify(validation.errors));
  });
});

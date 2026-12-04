import assert from "node:assert/strict";
import { describe, it } from "node:test";

import {
  validateScenarioDraftInput,
  type EnvironmentRecord,
  type ScenarioRecord,
} from "@testlab/contracts";
import {
  buildDraftPayloadFromForm,
  createDefaultAssertionRow,
  createNeutralDraftState,
  removeDraftStep,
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
});

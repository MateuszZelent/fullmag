import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import path from "node:path";
import { describe, it } from "node:test";
import { fileURLToPath } from "node:url";

import {
  canonicalizeScenarioYaml,
  hasOracleParityAssertions,
  resolveTestRepositoryLayout,
  validateModeAndScope,
  validateScenarioDraftInput,
} from "../dist/index.js";

import type { NumericCloseAssertion } from "../dist/index.js";

const __dirname = path.dirname(fileURLToPath(import.meta.url));

describe("validateModeAndScope", () => {
  it("accepts solver_headless without ui_scope", () => {
    const result = validateModeAndScope("solver_headless", null);
    assert.equal(result.ok, true);
    assert.equal(result.errors.length, 0);
  });

  it("rejects solver_headless when ui_scope is supplied", () => {
    const result = validateModeAndScope("solver_headless", "interface_only");
    assert.equal(result.ok, false);
    assert.ok(result.errors.some((e) => e.field === "ui_scope"));
  });

  it("accepts ui with interface_only and interface_and_solver", () => {
    assert.equal(validateModeAndScope("ui", "interface_only").ok, true);
    assert.equal(validateModeAndScope("ui", "interface_and_solver").ok, true);
  });

  it("rejects ui when ui_scope is omitted or null", () => {
    assert.equal(validateModeAndScope("ui", undefined).ok, false);
    assert.equal(validateModeAndScope("ui", null).ok, false);
    assert.equal(validateModeAndScope("ui", "").ok, false);
  });

  it("rejects unknown mode and unknown ui_scope values", () => {
    assert.equal(validateModeAndScope("batch_unknown", null).ok, false);
    assert.equal(validateModeAndScope("ui", "solver_only").ok, false);
  });
});

describe("validateScenarioDraftInput", () => {
  it("normalizes a valid solver_headless draft into testlab/v1 manifest and backend test paths", () => {
    const res = validateScenarioDraftInput({
      scenario_id: "solver-smoke-01",
      title: "Baseline solver smoke scenario",
      goal: "Verify headless execution and numeric tolerance check on neutral dataset.",
      author: "operator-a",
      mode: "solver_headless",
      target: "solver-runtime-cpu",
      profile: "solver-cpu-default",
      timeout_s: 120,
      steps: [
        { step_id: "s1", action: "Submit neutral problem configuration to adapter." },
      ],
      assertions: [
        {
          assertion_id: "a1",
          step_id: "s1",
          kind: "solver.completed",
          expected_profile: "solver-cpu-default",
        },
        {
          assertion_id: "a2",
          step_id: "s1",
          kind: "numeric.close",
          actual: { artifact: "output/summary.json", field: "scalar_metric" },
          reference: { field: "scalar_metric", source: "neutral-ref-v1" },
          unit: "1",
          atol: 1e-6,
          rtol: 1e-4,
        },
      ],
    });

    assert.equal(res.ok, true, JSON.stringify(res.errors));
    assert.equal(res.manifest?.schema_version, "testlab/v1");
    assert.equal(res.manifest?.entrypoint, "scenario.py");
    assert.equal("ui_scope" in (res.manifest ?? {}), false);
    assert.equal(res.layout?.manifest_path, "<backend>/tests/solver-smoke-01/scenario.yaml");
    assert.equal(res.layout?.entrypoint_path, "<backend>/tests/solver-smoke-01/scenario.py");
    assert.equal(res.layout?.runner_service, "runner-solver");

    const yaml = canonicalizeScenarioYaml(res.manifest!);
    assert.match(yaml, /^schema_version: testlab\/v1/m);
    assert.match(yaml, /^entrypoint: scenario\.py$/m);
    assert.doesNotMatch(yaml, /^ui_scope:/m);
  });

  it("normalizes a valid ui interface_and_solver draft into Playwright test paths", () => {
    const res = validateScenarioDraftInput({
      scenario_id: "ui-full-path-01",
      title: "UI triggers computation and observes status",
      goal: "Confirm UI workflow dispatches solver computation and binds execution evidence.",
      author: "operator-b",
      mode: "ui",
      ui_scope: "interface_and_solver",
      target: "application-ui",
      profile: "chromium-headless",
      timeout_s: 90,
      steps: [
        { step_id: "s1", action: "Open workspace and trigger run control." },
      ],
      assertions: [
        {
          assertion_id: "a1",
          step_id: "s1",
          kind: "ui.visible",
          locator: { test_id: "observed-result" },
          expected: true,
        },
        {
          assertion_id: "a2",
          step_id: "s1",
          kind: "solver.completed",
        },
      ],
    });

    assert.equal(res.ok, true, JSON.stringify(res.errors));
    assert.equal(res.manifest?.entrypoint, "scenario.spec.ts");
    assert.equal(res.manifest?.ui_scope, "interface_and_solver");
    assert.equal(res.layout?.manifest_path, "<frontend>/tests/ui-full-path-01/scenario.yaml");
    assert.equal(res.layout?.entrypoint_path, "<frontend>/tests/ui-full-path-01/scenario.spec.ts");
    assert.equal(res.layout?.runner_service, "runner-ui");

    const yaml = canonicalizeScenarioYaml(res.manifest!);
    assert.match(yaml, /^ui_scope: interface_and_solver$/m);
    assert.match(yaml, /^entrypoint: scenario\.spec\.ts$/m);
  });

  it("rejects assertions referencing a non-existent step_id", () => {
    const res = validateScenarioDraftInput({
      scenario_id: "ui-bad-step-ref",
      title: "Invalid step reference",
      goal: "Should fail validation.",
      mode: "ui",
      ui_scope: "interface_only",
      target: "application-ui",
      profile: "chromium",
      timeout_s: 60,
      steps: [{ step_id: "s1", action: "Open view." }],
      assertions: [
        {
          assertion_id: "a1",
          step_id: "s99",
          kind: "ui.visible",
          locator: { test_id: "panel" },
          expected: true,
        },
      ],
    });
    assert.equal(res.ok, false);
    assert.ok(res.errors.some((e) => e.field.includes("assertions[0].step_id")));
  });

  it("rejects mismatched entrypoint extension for mode", () => {
    const res = validateScenarioDraftInput({
      scenario_id: "ui-wrong-entry",
      title: "Wrong entrypoint",
      goal: "Reject scenario.py for UI mode.",
      mode: "ui",
      ui_scope: "interface_only",
      entrypoint: "scenario.py",
      target: "application-ui",
      profile: "chromium",
      timeout_s: 60,
      steps: [{ step_id: "s1", action: "Open view." }],
      assertions: [
        {
          assertion_id: "a1",
          step_id: "s1",
          kind: "ui.visible",
          locator: { test_id: "panel" },
          expected: true,
        },
      ],
    });
    assert.equal(res.ok, false);
    assert.ok(res.errors.some((e) => e.field === "entrypoint"));
  });

  it("rejects interface_and_solver without solver.completed assertion", () => {
    const res = validateScenarioDraftInput({
      scenario_id: "ui-missing-solver",
      title: "Missing solver assertion",
      goal: "Full path requires both UI assertion and solver.completed.",
      mode: "ui",
      ui_scope: "interface_and_solver",
      target: "application-ui",
      profile: "chromium",
      timeout_s: 60,
      steps: [{ step_id: "s1", action: "Run workflow." }],
      assertions: [
        {
          assertion_id: "a1",
          step_id: "s1",
          kind: "ui.visible",
          locator: { test_id: "status" },
          expected: true,
        },
      ],
    });
    assert.equal(res.ok, false);
    assert.ok(res.errors.some((e) => e.field === "assertions"));
  });

  it("rejects negative tolerances on numeric.close", () => {
    const res = validateScenarioDraftInput({
      scenario_id: "solver-neg-tol",
      title: "Negative tolerance check",
      goal: "Negative atol/rtol must be rejected.",
      mode: "solver_headless",
      target: "solver-runtime-cpu",
      profile: "solver-cpu-default",
      timeout_s: 60,
      steps: [{ step_id: "s1", action: "Run script." }],
      assertions: [
        { assertion_id: "a1", step_id: "s1", kind: "solver.completed" },
        {
          assertion_id: "a2",
          step_id: "s1",
          kind: "numeric.close",
          actual: { artifact: "out.json", field: "v" },
          reference: { field: "v" },
          unit: "1",
          atol: -0.1,
          rtol: 0,
        },
      ],
    });
    assert.equal(res.ok, false);
    assert.ok(res.errors.some((e) => e.field.includes("atol")));
  });

  it("rejects non-numeric atol and rtol values instead of coercing them to numbers", () => {
    for (const badVal of [null, "", false, true, "1e-6", Number.NaN, Number.POSITIVE_INFINITY]) {
      const res = validateScenarioDraftInput({
        scenario_id: "solver-bad-tol-type",
        title: "Strict tolerance type check",
        goal: "Non-number atol/rtol must be rejected.",
        mode: "solver_headless",
        target: "solver-runtime-cpu",
        profile: "solver-cpu-default",
        timeout_s: 60,
        steps: [{ step_id: "s1", action: "Run script." }],
        assertions: [
          { assertion_id: "a1", step_id: "s1", kind: "solver.completed" },
          {
            assertion_id: "a2",
            step_id: "s1",
            kind: "numeric.close",
            actual: { artifact: "result_summary.json", field: "v" },
            reference: { field: "v" },
            unit: "1",
            atol: badVal as unknown as number,
            rtol: badVal as unknown as number,
          },
        ],
      });
      assert.equal(res.ok, false, `Expected failure for bad tolerance value: ${String(badVal)}`);
      assert.ok(res.errors.some((e) => e.field === "assertions[1].atol" && e.code === "INVALID_ATOL"));
      assert.ok(res.errors.some((e) => e.field === "assertions[1].rtol" && e.code === "INVALID_RTOL"));
    }
  });

  it("rejects extra name or unknown properties on test_id locator and empty name on role locator", () => {
    const baseUiDraft = {
      scenario_id: "ui-locator-strict",
      title: "Strict UI locator check",
      goal: "Verify locator schema parity.",
      mode: "ui",
      ui_scope: "interface_only",
      target: "application-ui",
      profile: "chromium-headless",
      timeout_s: 60,
      steps: [{ step_id: "s1", action: "Open screen." }],
    };

    const withExtraName = validateScenarioDraftInput({
      ...baseUiDraft,
      assertions: [
        {
          assertion_id: "a1",
          step_id: "s1",
          kind: "ui.visible",
          locator: { test_id: "run-btn", name: "Run" } as unknown as { test_id: string },
          expected: true,
        },
      ],
    });
    assert.equal(withExtraName.ok, false);
    assert.ok(withExtraName.errors.some((e) => e.code === "INVALID_LOCATOR"));

    const roleEmptyName = validateScenarioDraftInput({
      ...baseUiDraft,
      assertions: [
        {
          assertion_id: "a1",
          step_id: "s1",
          kind: "ui.visible",
          locator: { role: "button", name: "   " },
          expected: true,
        },
      ],
    });
    assert.equal(roleEmptyName.ok, false);
    assert.ok(roleEmptyName.errors.some((e) => e.code === "INVALID_LOCATOR"));

    const validRoleName = validateScenarioDraftInput({
      ...baseUiDraft,
      assertions: [
        {
          assertion_id: "a1",
          step_id: "s1",
          kind: "ui.visible",
          locator: { role: "button", name: "Run" },
          expected: true,
        },
      ],
    });
    assert.equal(validRoleName.ok, true, JSON.stringify(validRoleName.errors));
  });

  it("enforces minLength: 1 on ui.text.expected in scenario-v1.schema.json and aligns solver template artifact path", () => {
    const schemaPath = path.resolve(__dirname, "../scenario-v1.schema.json");
    const schema = JSON.parse(readFileSync(schemaPath, "utf8")) as {
      properties: {
        assertions: {
          items: {
            oneOf: Array<{
              properties?: {
                kind?: { const?: string };
                expected?: { type?: string; minLength?: number };
              };
            }>;
          };
        };
      };
    };
    const uiTextBranch = schema.properties.assertions.items.oneOf.find(
      (branch) => branch.properties?.kind?.const === "ui.text",
    );
    assert.ok(uiTextBranch, "ui.text branch must exist in scenario-v1.schema.json");
    assert.equal(uiTextBranch.properties?.expected?.minLength, 1);

    const templateYamlPath = path.resolve(
      __dirname,
      "../../authoring/templates/solver_headless/scenario.yaml",
    );
    const templateYaml = readFileSync(templateYamlPath, "utf8");
    assert.match(templateYaml, /^\s+artifact:\s+result_summary\.json$/m);
    assert.doesNotMatch(templateYaml, /artifact:\s+output\/result_summary\.json/);
  });

  it("resolves repository test layout cleanly for both modes", () => {
    const uiLayout = resolveTestRepositoryLayout("demo-ui", "ui");
    assert.equal(uiLayout.directory, "<frontend>/tests/demo-ui");
    assert.equal(uiLayout.entrypoint_filename, "scenario.spec.ts");

    const solverLayout = resolveTestRepositoryLayout("demo-solver", "solver_headless");
    assert.equal(solverLayout.directory, "<backend>/tests/demo-solver");
    assert.equal(solverLayout.entrypoint_filename, "scenario.py");
  });

  it("distinguishes string '-1' from numeric -1 in ui.value.expected YAML serialization", () => {
    const base = {
      scenario_id: "ui-value-type-distinction",
      title: "Numeric vs string ui.value",
      goal: "Verify YAML distinguishes string '-1' from numeric -1.",
      mode: "ui" as const,
      ui_scope: "interface_only" as const,
      target: "application-ui",
      profile: "chromium-headless",
      timeout_s: 60,
      steps: [{ step_id: "s1", action: "Inspect field value." }],
    };

    const strRes = validateScenarioDraftInput({
      ...base,
      assertions: [
        {
          assertion_id: "a1",
          step_id: "s1",
          kind: "ui.value",
          locator: { test_id: "val" },
          expected: "-1",
        },
      ],
    });
    const numRes = validateScenarioDraftInput({
      ...base,
      assertions: [
        {
          assertion_id: "a1",
          step_id: "s1",
          kind: "ui.value",
          locator: { test_id: "val" },
          expected: -1,
        },
      ],
    });
    assert.equal(strRes.ok, true);
    assert.equal(numRes.ok, true);
    assert.notEqual(strRes.manifest_yaml, numRes.manifest_yaml);
    assert.match(strRes.manifest_yaml!, /expected: "-1"/);
    assert.match(numRes.manifest_yaml!, /expected: -1$/m);
  });

  it("rejects malformed input entries, unsupported input sources, and path traversal without throwing", () => {
    const badRes = validateScenarioDraftInput({
      scenario_id: "solver-bad-inputs",
      title: "Malformed inputs check",
      goal: "Ensure validation rejects non-object inputs, bad sources, and '..' traversal.",
      mode: "solver_headless",
      inputs: [
        null as unknown as { path: string; sha256: string },
        {
          input_id: 123 as unknown as string,
          path: "../etc/passwd",
          sha256: "a".repeat(64),
          source: "untrusted_source" as unknown as "fixture",
        },
        {
          path: "outside.json",
          sha256: "b".repeat(64),
          source: "fixture",
        },
      ],
      steps: [{ step_id: "s1", action: "Run solver." }],
      assertions: [
        { assertion_id: "a1", step_id: "s1", kind: "solver.completed" },
        {
          assertion_id: "a2",
          step_id: "s1",
          kind: "numeric.close",
          actual: { artifact: "../../secret.json", field: "v" },
          reference: { field: "v" },
          unit: "1",
          atol: 1e-6,
          rtol: 1e-4,
        },
      ],
    });
    assert.equal(badRes.ok, false);
    assert.ok(badRes.errors.some((e) => e.code === "INVALID_INPUT"));
    assert.ok(badRes.errors.some((e) => e.code === "INVALID_INPUT_PATH"));
    assert.ok(badRes.errors.some((e) => e.code === "INVALID_INPUT_SOURCE"));
    assert.ok(badRes.errors.some((e) => e.code === "INVALID_FIXTURE_BOUNDARY"));
    assert.ok(badRes.errors.some((e) => e.code === "INVALID_NUMERIC_ACTUAL"));
  });

  it("validates and serializes MuMax3 oracle OVF provenance fields on numeric.close and detects oracle parity assertions", () => {
    const validSha = "a".repeat(64);
    const okRes = validateScenarioDraftInput({
      scenario_id: "mx3-oracle-frozen-prov",
      title: "Frozen MuMax3 OVF Reference",
      goal: "Verify OVF provenance fields round-trip cleanly without touching reference.sha256.",
      mode: "solver_headless",
      steps: [{ step_id: "s1", action: "Run study." }],
      assertions: [
        { assertion_id: "a1", step_id: "s1", kind: "solver.completed" },
        {
          assertion_id: "mx_frozen",
          step_id: "s1",
          kind: "numeric.close",
          actual: { artifact: "observables.json", field: "mx_final" },
          reference: {
            field: "mx_final",
            source: "mumax3_oracle",
            oracle_run_id: "run_oracle_1234",
            oracle_artifact_path: "final_m.ovf",
            oracle_artifact_sha256: validSha,
          },
          expected_value: -0.081426,
          unit: "1",
          atol: 1e-3,
          rtol: 0,
        },
        {
          assertion_id: "my_parity",
          step_id: "s1",
          kind: "parity.close",
          actual: { artifact: "observables.json", field: "my_final" },
          baseline: { source: "oracle_mumax3", field: "my_final" },
          unit: "1",
          atol: 1e-3,
          rtol: 0,
        },
      ],
    });
    assert.equal(okRes.ok, true, JSON.stringify(okRes.errors));
    assert.ok(okRes.manifest);
    assert.equal(hasOracleParityAssertions(okRes.manifest.assertions), true);
    assert.equal(
      hasOracleParityAssertions(okRes.manifest.assertions.filter((a) => a.kind !== "parity.close")),
      false,
    );
    const numA = okRes.manifest.assertions[1];
    assert.equal(numA?.kind, "numeric.close");
    if (numA?.kind === "numeric.close") {
      assert.equal(numA.reference.sha256, undefined);
      assert.equal(numA.reference.oracle_run_id, "run_oracle_1234");
      assert.equal(numA.reference.oracle_artifact_path, "final_m.ovf");
      assert.equal(numA.reference.oracle_artifact_sha256, validSha);
    }
    const yaml = canonicalizeScenarioYaml(okRes.manifest);
    assert.match(yaml, /oracle_run_id: run_oracle_1234/);
    assert.match(yaml, /oracle_artifact_path: final_m\.ovf/);
    assert.match(yaml, new RegExp(`oracle_artifact_sha256: ${validSha}`));

    const badProv = validateScenarioDraftInput({
      scenario_id: "mx3-oracle-bad-prov",
      title: "Bad OVF Provenance",
      goal: "Reject invalid oracle_artifact_sha256 and path traversal in oracle_artifact_path.",
      mode: "solver_headless",
      steps: [{ step_id: "s1", action: "Run study." }],
      assertions: [
        { assertion_id: "a1", step_id: "s1", kind: "solver.completed" },
        {
          assertion_id: "mx_bad",
          step_id: "s1",
          kind: "numeric.close",
          actual: { artifact: "observables.json", field: "mx_final" },
          reference: {
            field: "mx_final",
            oracle_artifact_path: "../escape.ovf",
            oracle_artifact_sha256: "not-a-sha256",
          },
          expected_value: 0.5,
          unit: "1",
          atol: 1e-3,
          rtol: 0,
        },
      ],
    });
    assert.equal(badProv.ok, false);
    assert.ok(badProv.errors.some((e) => e.code === "INVALID_ORACLE_ARTIFACT_PATH"));
    assert.ok(badProv.errors.some((e) => e.code === "INVALID_ORACLE_ARTIFACT_SHA256"));
  });

  it("rejects malformed or oversized oracle provenance before writing a scenario", () => {
    const cases = [
      ["oracle_run_id", null, "INVALID_ORACLE_RUN_ID"],
      ["oracle_run_id", "r".repeat(121), "INVALID_ORACLE_RUN_ID"],
      ["oracle_artifact_path", 42, "INVALID_ORACLE_ARTIFACT_PATH"],
      ["oracle_artifact_path", "", "INVALID_ORACLE_ARTIFACT_PATH"],
      ["oracle_artifact_path", "x".repeat(257) + ".ovf", "INVALID_ORACLE_ARTIFACT_PATH"],
      ["oracle_artifact_sha256", {}, "INVALID_ORACLE_ARTIFACT_SHA256"],
      ["oracle_artifact_sha256", " ", "INVALID_ORACLE_ARTIFACT_SHA256"],
    ] as const;
    for (const [field, value, code] of cases) {
      const result = validateScenarioDraftInput({
        scenario_id: "mx3-oracle-invalid-prov",
        title: "Invalid Oracle provenance",
        goal: "Reject invalid metadata before persisting a frozen result.",
        mode: "solver_headless",
        steps: [{ step_id: "s1", action: "Run study." }],
        assertions: [
          { assertion_id: "solver", step_id: "s1", kind: "solver.completed" },
          {
            assertion_id: "frozen", step_id: "s1", kind: "numeric.close",
            actual: { artifact: "observables.json", field: "mx_final" },
            reference: { field: "mx_final", [field]: value } as NumericCloseAssertion["reference"],
            expected_value: 0.5, unit: "1", atol: 1e-3, rtol: 0,
          },
        ],
      });
      assert.equal(result.ok, false, `accepted ${field}=${JSON.stringify(value)}`);
      assert.ok(result.errors.some((error) => error.code === code));
    }
  });

  it("accepts multi-day scenario timeout_s up to 72 hours (259200 s) and rejects above limit", () => {
    const base = {
      scenario_id: "long-fem-sweep-72h",
      title: "Multi-day FEM convergence sweep",
      goal: "Verify multi-day solver timeout budget up to 72 hours.",
      mode: "solver_headless" as const,
      steps: [{ step_id: "s1", action: "Run multi-hour FEM sweep." }],
      assertions: [
        { assertion_id: "a1", step_id: "s1", kind: "solver.completed" as const },
        {
          assertion_id: "a2",
          step_id: "s1",
          kind: "numeric.close" as const,
          actual: { artifact: "observables.json", field: "mx_final" },
          reference: { field: "mx_final", source: "analytical-ref" },
          expected_value: 1.0,
          unit: "1",
          atol: 1e-4,
          rtol: 1e-4,
        },
      ],
    };

    const ok72h = validateScenarioDraftInput({ ...base, timeout_s: 259_200 });
    assert.equal(ok72h.ok, true, JSON.stringify(ok72h.errors));
    assert.equal(ok72h.manifest?.timeout_s, 259_200);

    const overLimit = validateScenarioDraftInput({ ...base, timeout_s: 259_201 });
    assert.equal(overLimit.ok, false);
    assert.ok(overLimit.errors.some((e) => e.code === "INVALID_TIMEOUT"));
  });
});

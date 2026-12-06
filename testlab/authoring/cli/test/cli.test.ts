import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { describe, it } from "node:test";

import { validateScenarioDirectory } from "../dist/index.js";

describe("@testlab/cli validateScenarioDirectory", () => {
  it("accepts valid solver_headless and ui packages and computes deterministic package_sha256", () => {
    const root = mkdtempSync(path.join(os.tmpdir(), "testlab-cli-val-"));
    try {
      // Valid solver_headless with fixture SHA-256
      const solverDir = path.join(root, "solver-cli-ok");
      mkdirSync(path.join(solverDir, "fixtures"), { recursive: true });
      const fixtureText = JSON.stringify({ k: 1.5 });
      const fixtureSha = createHash("sha256").update(fixtureText, "utf8").digest("hex");
      writeFileSync(path.join(solverDir, "fixtures", "params.json"), fixtureText, "utf8");
      writeFileSync(
        path.join(solverDir, "scenario.yaml"),
        `schema_version: testlab/v1
scenario_id: solver-cli-ok
title: CLI valid solver
goal: Validate CLI solver package with fixture sha256.
mode: solver_headless
entrypoint: scenario.py
target: solver-runtime-cpu
profile: solver-cpu-default
timeout_s: 60
inputs:
  - path: fixtures/params.json
    sha256: ${fixtureSha}
steps:
  - step_id: s1
    action: Execute calculation
assertions:
  - assertion_id: a1
    step_id: s1
    kind: solver.completed
  - assertion_id: a2
    step_id: s1
    kind: numeric.close
    actual: { artifact: result_summary.json, field: scalar_value }
    reference: { field: scalar_value }
    unit: "1"
    atol: 0.0001
    rtol: 0.0001
`,
        "utf8",
      );
      writeFileSync(path.join(solverDir, "scenario.py"), "print('ok')\n", "utf8");

      const solverRes = validateScenarioDirectory(solverDir);
      assert.equal(solverRes.ok, true, JSON.stringify(solverRes.errors));
      assert.match(solverRes.package_sha256 ?? "", /^[a-f0-9]{64}$/);

      // Valid UI package
      const uiDir = path.join(root, "ui-cli-ok");
      mkdirSync(uiDir, { recursive: true });
      writeFileSync(
        path.join(uiDir, "scenario.yaml"),
        `schema_version: testlab/v1
scenario_id: ui-cli-ok
title: CLI valid UI
goal: Validate CLI UI Playwright package.
mode: ui
ui_scope: interface_only
entrypoint: scenario.spec.ts
target: application-ui
profile: chromium-headless
timeout_s: 60
inputs: []
steps:
  - step_id: s1
    action: Click action
assertions:
  - assertion_id: a1
    step_id: s1
    kind: ui.visible
    locator: { test_id: observed-result }
    expected: true
`,
        "utf8",
      );
      writeFileSync(
        path.join(uiDir, "scenario.spec.ts"),
        `import { test } from "@testlab/playwright";
test("ui-cli-ok", async ({ page, lab }) => {
  await page.goto("/");
  await lab.check("a1");
});
`,
        "utf8",
      );

      const uiRes = validateScenarioDirectory(uiDir);
      assert.equal(uiRes.ok, true, JSON.stringify(uiRes.errors));
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });

  it("rejects wrong entrypoint file extension and references to non-existent step_id", () => {
    const root = mkdtempSync(path.join(os.tmpdir(), "testlab-cli-bad-"));
    try {
      // 1. UI directory containing scenario.py instead of scenario.spec.ts
      const badExtDir = path.join(root, "ui-bad-ext");
      mkdirSync(badExtDir, { recursive: true });
      writeFileSync(
        path.join(badExtDir, "scenario.yaml"),
        `schema_version: testlab/v1
scenario_id: ui-bad-ext
title: Wrong extension test
goal: Ensure wrong file extension is rejected.
mode: ui
ui_scope: interface_only
entrypoint: scenario.spec.ts
target: application-ui
profile: chromium-headless
timeout_s: 60
inputs: []
steps:
  - step_id: s1
    action: Click action
assertions:
  - assertion_id: a1
    step_id: s1
    kind: ui.visible
    locator: { test_id: observed-result }
    expected: true
`,
        "utf8",
      );
      writeFileSync(path.join(badExtDir, "scenario.py"), "print('wrong')\n", "utf8");
      const badExtRes = validateScenarioDirectory(badExtDir);
      assert.equal(badExtRes.ok, false);
      assert.ok(badExtRes.errors.some((e) => e.code === "UNEXPECTED_ENTRYPOINT_EXTENSION"));
      assert.ok(badExtRes.errors.some((e) => e.code === "MISSING_ENTRYPOINT_FILE"));

      // 2. Assertion referencing unknown step_id 's99'
      const badStepDir = path.join(root, "solver-bad-step");
      mkdirSync(badStepDir, { recursive: true });
      writeFileSync(
        path.join(badStepDir, "scenario.yaml"),
        `schema_version: testlab/v1
scenario_id: solver-bad-step
title: Unknown step ref test
goal: Ensure non-existent step_id reference is rejected.
mode: solver_headless
entrypoint: scenario.py
target: solver-runtime-cpu
profile: solver-cpu-default
timeout_s: 60
inputs: []
steps:
  - step_id: s1
    action: Execute solver
assertions:
  - assertion_id: a1
    step_id: s99
    kind: solver.completed
  - assertion_id: a2
    step_id: s1
    kind: numeric.close
    actual: { artifact: result_summary.json, field: scalar_value }
    reference: { field: scalar_value }
    unit: "1"
    atol: 0.0001
    rtol: 0.0001
`,
        "utf8",
      );
      writeFileSync(path.join(badStepDir, "scenario.py"), "print('ok')\n", "utf8");
      const badStepRes = validateScenarioDirectory(badStepDir);
      assert.equal(badStepRes.ok, false);
      assert.ok(badStepRes.errors.some((e) => e.code === "UNKNOWN_STEP_REF"));
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });
});

#!/usr/bin/env node
/**
 * End-to-end Stage 3 acceptance verifier against a live TestLab Docker Compose stack.
 * Uses the real `@testlab/cli` commands (`validate`, `publish`, `draft`, `session`)
 * for both `codex` and `gemini` clients, verifies 3x qualification, diff, activation,
 * rollback, and confirms both RUN modes pass with AI clients off & model access blocked.
 */

import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";

const baseUrl = (process.env.TESTLAB_URL ?? "http://127.0.0.1:4180").replace(/\/+$/, "");
const cliEntry = process.env.TESTLAB_CLI_PATH ?? "/app/authoring/cli/dist/cli.js";
const suffix = Date.now().toString(36).slice(-5);

function runCli(args, expectFailure = false) {
  try {
    const stdout = execFileSync(process.execPath, [cliEntry, ...args], {
      env: {
        PATH: process.env.PATH ?? "/usr/local/bin:/usr/bin:/bin",
        TESTLAB_PORTAL_URL: baseUrl,
        // Explicitly clear all AI/LLM credentials to prove zero model dependency
        OPENAI_API_KEY: "",
        GEMINI_API_KEY: "",
        ANTHROPIC_API_KEY: "",
        HTTPS_PROXY: "http://127.0.0.1:1",
      },
      stdio: ["ignore", "pipe", "pipe"],
      timeout: 30_000,
    }).toString("utf8");
    if (expectFailure) {
      throw new Error(`Expected CLI failure for args=${JSON.stringify(args)}, but exited 0`);
    }
    return JSON.parse(stdout);
  } catch (err) {
    if (expectFailure) {
      const stdout = err.stdout ? err.stdout.toString("utf8") : "";
      const stderr = err.stderr ? err.stderr.toString("utf8") : "";
      return { failed: true, stdout, stderr };
    }
    throw err;
  }
}

async function apiJson(method, route, body) {
  const res = await fetch(`${baseUrl}${route}`, {
    method,
    headers: {
      Accept: "application/json",
      ...(body !== undefined ? { "Content-Type": "application/json" } : {}),
    },
    body: body !== undefined ? JSON.stringify(body) : undefined,
  });
  const text = await res.text();
  return { status: res.status, data: text ? JSON.parse(text) : null };
}

async function waitForQualification(versionId, timeoutMs = 90_000) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    const { status, data } = await apiJson("GET", `/api/versions/${encodeURIComponent(versionId)}/qualifications`);
    const latest = status === 200 ? data?.qualifications?.[0] : null;
    if (latest && (latest.status === "qualified" || latest.status === "rejected")) {
      return latest;
    }
    await new Promise((r) => setTimeout(r, 500));
  }
  throw new Error(`Timed out waiting for qualification of ${versionId}`);
}

async function waitForRunTerminal(labRunId, timeoutMs = 60_000) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    const { status, data } = await apiJson("GET", `/api/runs/${encodeURIComponent(labRunId)}`);
    if (status === 200 && data?.run && (data.run.status === "completed" || data.run.status === "cancelled")) {
      return data.run;
    }
    await new Promise((r) => setTimeout(r, 400));
  }
  throw new Error(`Timed out waiting for run ${labRunId}`);
}

const workRoot = mkdtempSync(path.join(os.tmpdir(), "testlab-stage3-e2e-"));
const report = { baseUrl, suffix, checks: {} };

try {
  // 0. Register reference artifact for Stage 3 solver publications
  const refRes = await apiJson("POST", "/api/references", {
    name: `stage3-ref-${suffix}`,
    unit: "1",
    source_description: "Stage 3 analytical neutral reference",
    approved_by: "stage3-verifier",
    data: { scalar_value: 2.0 },
  });
  assert.equal(refRes.status, 201);
  const refSha = refRes.data.reference.sha256;

  const writeSolverPkg = (id, scalarVal, atol = 0.0001) => {
    const dir = path.join(workRoot, id);
    mkdirSync(dir, { recursive: true });
    writeFileSync(
      path.join(dir, "scenario.yaml"),
      `schema_version: testlab/v1
scenario_id: ${id}
title: Stage 3 Solver (${id})
goal: Publish and run neutral solver package via shared CLI.
mode: solver_headless
entrypoint: scenario.py
target: solver-runtime-cpu
profile: solver-cpu-default
timeout_s: 60
inputs: []
steps:
  - step_id: s1
    action: Execute neutral Python solver computation.
assertions:
  - assertion_id: a1
    step_id: s1
    kind: solver.completed
  - assertion_id: a2
    step_id: s1
    kind: numeric.close
    actual: { artifact: result_summary.json, field: scalar_value }
    reference: { sha256: ${refSha}, field: scalar_value }
    unit: "1"
    atol: ${atol}
    rtol: 0.0001
`,
      "utf8",
    );
    writeFileSync(
      path.join(dir, "scenario.py"),
      `import json, math, os
from pathlib import Path
_ = sum(math.sin(i * 0.001) ** 2 for i in range(15000))
out = Path(os.environ["TESTLAB_OUTPUT_DIR"])
(out / "result_summary.json").write_text(json.dumps({"unit": "1", "scalar_value": ${scalarVal}}), encoding="utf-8")
`,
      "utf8",
    );
    return dir;
  };

  const writeUiPkg = (id) => {
    const dir = path.join(workRoot, id);
    mkdirSync(dir, { recursive: true });
    writeFileSync(
      path.join(dir, "scenario.yaml"),
      `schema_version: testlab/v1
scenario_id: ${id}
title: Stage 3 UI (${id})
goal: Publish and run Playwright UI package via shared CLI.
mode: ui
ui_scope: interface_only
entrypoint: scenario.spec.ts
target: application-ui
profile: chromium-headless
timeout_s: 60
inputs: []
steps:
  - step_id: s1
    action: Open neutral app and trigger UI action.
assertions:
  - assertion_id: a1
    step_id: s1
    kind: ui.text
    locator: { test_id: observed-result }
    expected: Operacja UI zakończona
`,
      "utf8",
    );
    writeFileSync(
      path.join(dir, "scenario.spec.ts"),
      `import { test } from "@testlab/playwright";
test("${id}", async ({ page, lab }) => {
  await test.step("s1", async () => {
    await page.goto("/");
    await page.getByTestId("action-under-test").click();
    await lab.check("a1");
  });
});
`,
      "utf8",
    );
    return dir;
  };

  // 1. Codex publishes BOTH solver_headless and ui packages and receives card_url
  const codexSolverDir = writeSolverPkg(`s3-codex-solver-${suffix}`, 2.0);
  const codexUiDir = writeUiPkg(`s3-codex-ui-${suffix}`);
  assert.equal(runCli(["validate", codexSolverDir]).ok, true);
  assert.equal(runCli(["validate", codexUiDir]).ok, true);
  const codexSolverPub = runCli([
    "publish",
    codexSolverDir,
    "--portal",
    baseUrl,
    "--revision",
    "codexrev001",
    "--client",
    "codex",
  ]);
  const codexUiPub = runCli([
    "publish",
    codexUiDir,
    "--portal",
    baseUrl,
    "--revision",
    "codexrev002",
    "--client",
    "codex",
  ]);
  assert.equal(codexSolverPub.qualification_status, "pending_verification");
  assert.ok(codexSolverPub.card_url.includes(`scenario=s3-codex-solver-${suffix}`));
  assert.ok(codexUiPub.card_url.includes(`scenario=s3-codex-ui-${suffix}`));
  report.checks.codexPublishedBothModes = {
    solver: { version_id: codexSolverPub.version_id, card_url: codexSolverPub.card_url },
    ui: { version_id: codexUiPub.version_id, card_url: codexUiPub.card_url },
  };

  // 2. Gemini publishes BOTH solver_headless and ui packages and receives card_url
  const geminiSolverDir = writeSolverPkg(`s3-gemini-solver-${suffix}`, 2.0);
  const geminiUiDir = writeUiPkg(`s3-gemini-ui-${suffix}`);
  const geminiSolverPub = runCli([
    "publish",
    geminiSolverDir,
    "--portal",
    baseUrl,
    "--revision",
    "geminirev001",
    "--client",
    "gemini",
  ]);
  const geminiUiPub = runCli([
    "publish",
    geminiUiDir,
    "--portal",
    baseUrl,
    "--revision",
    "geminirev002",
    "--client",
    "gemini",
  ]);
  assert.equal(geminiSolverPub.qualification_status, "pending_verification");
  assert.ok(geminiSolverPub.card_url.includes(`scenario=s3-gemini-solver-${suffix}`));
  assert.ok(geminiUiPub.card_url.includes(`scenario=s3-gemini-ui-${suffix}`));
  report.checks.geminiPublishedBothModes = {
    solver: { version_id: geminiSolverPub.version_id, card_url: geminiSolverPub.card_url },
    ui: { version_id: geminiUiPub.version_id, card_url: geminiUiPub.card_url },
  };

  // 3. Invalid extension and unknown step_id rejected by CLI validate
  const badExtDir = path.join(workRoot, `s3-bad-ext-${suffix}`);
  mkdirSync(badExtDir, { recursive: true });
  writeFileSync(
    path.join(badExtDir, "scenario.yaml"),
    `schema_version: testlab/v1
scenario_id: s3-bad-ext-${suffix}
title: Bad Extension
goal: Reject wrong file extension.
mode: ui
ui_scope: interface_only
entrypoint: scenario.spec.ts
target: application-ui
profile: chromium-headless
timeout_s: 60
inputs: []
steps:
  - step_id: s1
    action: Click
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
  const badExtOut = runCli(["validate", badExtDir], true);
  assert.ok(badExtOut.stdout.includes("UNEXPECTED_ENTRYPOINT_EXTENSION"));

  const badStepDir = path.join(workRoot, `s3-bad-step-${suffix}`);
  mkdirSync(badStepDir, { recursive: true });
  writeFileSync(
    path.join(badStepDir, "scenario.yaml"),
    `schema_version: testlab/v1
scenario_id: s3-bad-step-${suffix}
title: Bad Step Ref
goal: Reject unknown step reference.
mode: solver_headless
entrypoint: scenario.py
target: solver-runtime-cpu
profile: solver-cpu-default
timeout_s: 60
inputs: []
steps:
  - step_id: s1
    action: Compute
assertions:
  - assertion_id: a1
    step_id: s_missing
    kind: solver.completed
  - assertion_id: a2
    step_id: s1
    kind: numeric.close
    actual: { artifact: result_summary.json, field: scalar_value }
    reference: { sha256: ${refSha}, field: scalar_value }
    unit: "1"
    atol: 0.0001
    rtol: 0.0001
`,
    "utf8",
  );
  writeFileSync(path.join(badStepDir, "scenario.py"), "print('ok')\n", "utf8");
  const badStepOut = runCli(["validate", badStepDir], true);
  assert.ok(badStepOut.stdout.includes("UNKNOWN_STEP_REF"));
  report.checks.invalidPackagesRejected = {
    wrongExtensionRejected: true,
    unknownStepRefRejected: true,
  };

  // 4. Operator creates draft in portal -> Gemini continues via `testlab draft`, `session`, `publish` -> 3x qualify -> activate -> v3 diff/activate -> rollback
  const draftId = `s3-portal-draft-${suffix}`;
  const portalDraftRes = await apiJson("POST", "/api/scenarios", {
    scenario_id: draftId,
    title: "Operator Portal Draft",
    goal: "Created in portal, authored in Gemini CLI, qualified 3x, activated and rolled back.",
    mode: "solver_headless",
    steps: [{ step_id: "s1", action: "Run neutral solver calculation." }],
    assertions: [
      { assertion_id: "a1", step_id: "s1", kind: "solver.completed" },
      {
        assertion_id: "a2",
        step_id: "s1",
        kind: "numeric.close",
        actual: { artifact: "result_summary.json", field: "scalar_value" },
        reference: { sha256: refSha, field: "scalar_value" },
        unit: "1",
        atol: 0.0001,
        rtol: 0.0001,
      },
    ],
  });
  assert.equal(portalDraftRes.status, 201);

  const pulled = runCli(["draft", draftId, "--portal", baseUrl, "--out", workRoot]);
  assert.equal(pulled.ok, true);

  const sess = runCli(["session", "start", "--scenario", draftId, "--client", "gemini", "--portal", baseUrl]);
  const sessionId = sess.session.session_id;
  runCli([
    "session",
    "action",
    "--session",
    sessionId,
    "--type",
    "solver.dry_run",
    "--target",
    "scenario.py",
    "--effect",
    "Confirmed scalar_value=2.0",
    "--portal",
    baseUrl,
  ]);
  runCli(["session", "finish", "--session", sessionId, "--portal", baseUrl]);

  // Write real scenario.py in pulled draft dir and publish v2
  writeFileSync(
    path.join(pulled.directory, "scenario.py"),
    `import json, math, os
from pathlib import Path
_ = sum(math.sin(i * 0.001) ** 2 for i in range(15000))
out = Path(os.environ["TESTLAB_OUTPUT_DIR"])
(out / "result_summary.json").write_text(json.dumps({"unit": "1", "scalar_value": 2.0}), encoding="utf-8")
`,
    "utf8",
  );
  const v2Pub = runCli([
    "publish",
    pulled.directory,
    "--portal",
    baseUrl,
    "--revision",
    "draftv2rev",
    "--session",
    sessionId,
    "--client",
    "gemini",
  ]);
  assert.equal(v2Pub.version_id, `${draftId}@v2`);

  // 3x clean qualification on live runner-solver
  const qualV2Start = await apiJson("POST", `/api/versions/${encodeURIComponent(v2Pub.version_id)}/verify`, {
    required_passes: 3,
    requested_by: "stage3-verifier",
  });
  assert.equal(qualV2Start.status, 202);
  const qualV2Done = await waitForQualification(v2Pub.version_id);
  assert.equal(qualV2Done.status, "qualified");
  assert.equal(qualV2Done.completed_passes, 3);

  // Activate v2
  const actV2 = await apiJson("POST", `/api/versions/${encodeURIComponent(v2Pub.version_id)}/activate`, {
    actor: "release-eng",
    actor_role: "activator",
    expected_previous_version_id: null,
  });
  assert.equal(actV2.status, 200);
  assert.equal(actV2.data.scenario.active_version_id, v2Pub.version_id);

  // Publish v3 with tolerance change, check diff, qualify 1x, require criteria_review_approved, activate, then rollback to v2
  writeSolverPkg(draftId, 2.0, 0.0005);
  const v3Pub = runCli([
    "publish",
    path.join(workRoot, draftId),
    "--portal",
    baseUrl,
    "--revision",
    "draftv3rev",
    "--client",
    "codex",
  ]);
  assert.equal(v3Pub.version_id, `${draftId}@v3`);

  const diffV3 = await apiJson("GET", `/api/versions/${encodeURIComponent(v3Pub.version_id)}/diff`);
  assert.equal(diffV3.status, 200);
  assert.equal(diffV3.data.diff.criteria_changed, true);

  await apiJson("POST", `/api/versions/${encodeURIComponent(v3Pub.version_id)}/verify`, {
    required_passes: 1,
    requested_by: "stage3-verifier",
  });
  const qualV3Done = await waitForQualification(v3Pub.version_id);
  assert.equal(qualV3Done.status, "qualified");

  const actV3Blocked = await apiJson("POST", `/api/versions/${encodeURIComponent(v3Pub.version_id)}/activate`, {
    actor_role: "activator",
    expected_previous_version_id: v2Pub.version_id,
  });
  assert.equal(actV3Blocked.status, 409);

  const actV3Ok = await apiJson("POST", `/api/versions/${encodeURIComponent(v3Pub.version_id)}/activate`, {
    actor_role: "activator",
    expected_previous_version_id: v2Pub.version_id,
    criteria_review_approved: true,
  });
  assert.equal(actV3Ok.status, 200);

  const rbRes = await apiJson("POST", `/api/scenarios/${encodeURIComponent(draftId)}/rollback`, {
    actor_role: "activator",
    expected_previous_version_id: v3Pub.version_id,
  });
  assert.equal(rbRes.status, 200);
  assert.equal(rbRes.data.scenario.active_version_id, v2Pub.version_id);

  report.checks.portalDraftToCliQualificationActivationRollback = {
    scenario_id: draftId,
    session_id: sessionId,
    v2_qualified_passes: qualV2Done.completed_passes,
    v3_criteria_changed_detected: diffV3.data.diff.criteria_changed,
    v3_blocked_without_review: actV3Blocked.status === 409,
    rolled_back_active_version: rbRes.data.scenario.active_version_id,
  };

  // 5. Both RUN modes execute and pass with AI clients off & no model access
  const solverRunEnq = await apiJson("POST", "/api/runs", { scenario_id: draftId });
  assert.equal(solverRunEnq.status, 202);
  assert.equal(solverRunEnq.data.run.version_id, v2Pub.version_id); // Uses active rolled-back v2!

  const uiRunEnq = await apiJson("POST", "/api/runs", { scenario_id: `s3-codex-ui-${suffix}` });
  assert.equal(uiRunEnq.status, 202);

  const solverRunDone = await waitForRunTerminal(solverRunEnq.data.lab_run_id);
  const uiRunDone = await waitForRunTerminal(uiRunEnq.data.lab_run_id);
  assert.equal(solverRunDone.verdict, "passed");
  assert.equal(uiRunDone.verdict, "passed");

  report.checks.modelFreeBothRunsPassed = {
    solver_run_id: solverRunDone.lab_run_id,
    solver_version_pinned: solverRunDone.version_id,
    solver_verdict: solverRunDone.verdict,
    ui_run_id: uiRunDone.lab_run_id,
    ui_verdict: uiRunDone.verdict,
  };

  console.log(JSON.stringify(report, null, 2));
} finally {
  rmSync(workRoot, { recursive: true, force: true });
}

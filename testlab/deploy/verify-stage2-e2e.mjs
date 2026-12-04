#!/usr/bin/env node
/**
 * End-to-end Stage 2 acceptance verifier against a live TestLab Docker Compose stack:
 *   portal + runner-solver + runner-ui + target-app (--profile demo-target)
 *
 * Verifies all 10 Stage 2 criteria from Section 7 of the TestLab v3.2 plan.
 */

import assert from "node:assert/strict";

const baseUrl = (process.env.TESTLAB_URL ?? "http://127.0.0.1:4180").replace(/\/+$/, "");
const solverWorkerToken = process.env.TESTLAB_SOLVER_WORKER_TOKEN ?? "testlab-local-solver-token-v1";
const uiWorkerToken = process.env.TESTLAB_UI_WORKER_TOKEN ?? "testlab-local-ui-token-v1";
const suffix = Date.now().toString(36).slice(-5);

async function apiJson(method, route, body, extraHeaders = {}) {
  const res = await fetch(`${baseUrl}${route}`, {
    method,
    headers: {
      Accept: "application/json",
      ...(body !== undefined ? { "Content-Type": "application/json" } : {}),
      ...extraHeaders,
    },
    body: body !== undefined ? JSON.stringify(body) : undefined,
  });
  const text = await res.text();
  const data = text ? JSON.parse(text) : null;
  return { status: res.status, data };
}

async function waitForWorkersOnline(timeoutMs = 45_000) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    const { status, data } = await apiJson("GET", "/api/status");
    if (
      status === 200 &&
      data?.workers?.solver_headless?.online >= 1 &&
      data?.workers?.ui?.online >= 1
    ) {
      return data;
    }
    await new Promise((r) => setTimeout(r, 1000));
  }
  throw new Error("Timed out waiting for both runner-solver and runner-ui workers to come online.");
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
  throw new Error(`Timed out waiting for run ${labRunId} to finish.`);
}

function makePythonScript(scalarValue, sleepS = 0) {
  return `
import json, math, os, time
from pathlib import Path

assert "TESTLAB_WORKER_TOKEN" not in os.environ
if ${sleepS} > 0:
    time.sleep(${sleepS})
out_dir = Path(os.environ["TESTLAB_OUTPUT_DIR"])
_ = sum(math.sin(i * 0.001) ** 2 + math.cos(i * 0.001) ** 2 for i in range(30000))
(out_dir / "result_summary.json").write_text(
    json.dumps({"unit": "1", "scalar_value": ${scalarValue}}, indent=2),
    encoding="utf-8",
)
print("exec:", os.environ["TESTLAB_TARGET_EXECUTION_ID"])
`.trimStart();
}

const report = { baseUrl, suffix, checks: {} };

// 0. Both live workers online
const initialStatus = await waitForWorkersOnline();
report.checks.workersOnline = {
  solver: initialStatus.workers.solver_headless.online,
  ui: initialStatus.workers.ui.online,
};

// 1. Register approved reference artifact
const refResp = await apiJson("POST", "/api/references", {
  name: `stage2-ref-${suffix}`,
  unit: "1",
  source_description: "Neutral Stage 2 analytical scalar baseline",
  approved_by: "stage2-verifier",
  data: { scalar_value: 2.5 },
});
assert.equal(refResp.status, 201, `Reference registration failed: ${JSON.stringify(refResp)}`);
const refSha = refResp.data.reference.sha256;
report.checks.referenceRegistered = { reference_id: refResp.data.reference.reference_id, sha256: refSha };

// Helper to create scenario + enqueue
async function createScenario(payload) {
  const res = await apiJson("POST", "/api/scenarios", payload);
  assert.equal(res.status, 201, `Create scenario ${payload.scenario_id} failed: ${JSON.stringify(res)}`);
  return res.data.scenario;
}

async function enqueue(payload) {
  const res = await apiJson("POST", "/api/runs", payload);
  assert.equal(res.status, 202, `Enqueue failed: ${JSON.stringify(res)}`);
  return res.data;
}

// 2. Solver PASS
const sPassId = `s2-solver-pass-${suffix}`;
await createScenario({
  scenario_id: sPassId,
  title: "Stage 2 Solver Pass",
  goal: "Confirm real scenario.py execution passes numeric.close and records telemetry.jsonl.",
  mode: "solver_headless",
  profile: "solver-cpu-default",
  entrypoint_source: makePythonScript(2.50002),
  steps: [{ step_id: "s1", action: "Execute neutral Python calculation." }],
  assertions: [
    { assertion_id: "a1", step_id: "s1", kind: "solver.completed" },
    {
      assertion_id: "a2",
      step_id: "s1",
      kind: "numeric.close",
      actual: { artifact: "result_summary.json", field: "scalar_value" },
      reference: { sha256: refSha, field: "scalar_value" },
      unit: "1",
      atol: 1e-4,
      rtol: 1e-4,
    },
  ],
});
const sPassEnq = await enqueue({ scenario_id: sPassId });
const sPassRun = await waitForRunTerminal(sPassEnq.lab_run_id);
assert.equal(sPassRun.verdict, "passed", `Expected solver pass, got ${JSON.stringify(sPassRun)}`);
const sPassAtt = sPassRun.attempts[0];
const sPassTelRes = await fetch(`${baseUrl}/api/attempts/${sPassAtt.attempt_id}/artifacts/telemetry.jsonl`);
assert.equal(sPassTelRes.status, 200);
const sPassTelRows = (await sPassTelRes.text()).trim().split("\n").map((l) => JSON.parse(l));
assert.ok(sPassTelRows.length >= 2);
for (const row of sPassTelRows) {
  assert.equal(row.attempt_id, sPassAtt.attempt_id);
  assert.equal(row.target_execution_id, sPassAtt.target_execution_id);
}
report.checks.solverPass = {
  run_id: sPassRun.lab_run_id,
  verdict: sPassRun.verdict,
  target_execution_id: sPassAtt.target_execution_id,
  telemetry_rows: sPassTelRows.length,
  cpu_time_s: sPassAtt.telemetry?.cpu_time_s,
  ram_peak_bytes: sPassAtt.telemetry?.ram_peak_bytes,
};

// 3. Solver FAIL (exceeded tolerance)
const sFailId = `s2-solver-fail-${suffix}`;
await createScenario({
  scenario_id: sFailId,
  title: "Stage 2 Solver Exceeded Tolerance",
  goal: "Confirm portal rejects values outside tolerance.",
  mode: "solver_headless",
  profile: "solver-cpu-default",
  entrypoint_source: makePythonScript(9.75),
  steps: [{ step_id: "s1", action: "Run calculation with deliberate numerical drift." }],
  assertions: [
    { assertion_id: "a1", step_id: "s1", kind: "solver.completed" },
    {
      assertion_id: "a2",
      step_id: "s1",
      kind: "numeric.close",
      actual: { artifact: "result_summary.json", field: "scalar_value" },
      reference: { sha256: refSha, field: "scalar_value" },
      unit: "1",
      atol: 1e-4,
      rtol: 1e-4,
    },
  ],
});
const sFailEnq = await enqueue({ scenario_id: sFailId });
const sFailRun = await waitForRunTerminal(sFailEnq.lab_run_id);
assert.equal(sFailRun.verdict, "failed", `Expected solver fail, got ${JSON.stringify(sFailRun)}`);
const failEv = sFailRun.attempts[0].evidence.find((e) => e.assertion_id === "a2");
assert.equal(failEv?.deviation?.reason, "TOLERANCE_EXCEEDED");
report.checks.solverToleranceFail = {
  run_id: sFailRun.lab_run_id,
  verdict: sFailRun.verdict,
  deviation: failEv?.deviation,
};

// 4. Solver INCOMPLETE (missing reference)
const sNoRefId = `s2-solver-noref-${suffix}`;
await createScenario({
  scenario_id: sNoRefId,
  title: "Stage 2 Solver Missing Reference",
  goal: "Confirm missing reference produces incomplete verdict.",
  mode: "solver_headless",
  profile: "solver-cpu-default",
  entrypoint_source: makePythonScript(2.5),
  steps: [{ step_id: "s1", action: "Run script referencing missing SHA-256." }],
  assertions: [
    { assertion_id: "a1", step_id: "s1", kind: "solver.completed" },
    {
      assertion_id: "a2",
      step_id: "s1",
      kind: "numeric.close",
      actual: { artifact: "result_summary.json", field: "scalar_value" },
      reference: { sha256: "d".repeat(64), field: "scalar_value" },
      unit: "1",
      atol: 1e-4,
      rtol: 1e-4,
    },
  ],
});
const sNoRefEnq = await enqueue({ scenario_id: sNoRefId });
const sNoRefRun = await waitForRunTerminal(sNoRefEnq.lab_run_id);
assert.equal(sNoRefRun.verdict, "incomplete");
assert.ok(sNoRefRun.attempts[0].result?.verification_reasons.some((r) => r.includes("MISSING_REFERENCE_ARTIFACT")));
report.checks.solverMissingRefIncomplete = {
  run_id: sNoRefRun.lab_run_id,
  verdict: sNoRefRun.verdict,
  reasons: sNoRefRun.attempts[0].result?.verification_reasons,
};

// 5. Solver INCOMPLETE (GPU profile missing GPU telemetry, physical comparison preserved)
const sGpuEnq = await enqueue({
  scenario_id: sPassId,
  environment_id: "env-solver-gpu",
  requested_profile: "solver-gpu-default",
});
const sGpuRun = await waitForRunTerminal(sGpuEnq.lab_run_id);
assert.equal(sGpuRun.verdict, "incomplete", `Expected GPU missing telemetry incomplete, got ${JSON.stringify(sGpuRun)}`);
assert.equal(sGpuRun.attempts[0].result?.physical_verification_passed, true);
assert.equal(sGpuRun.attempts[0].telemetry?.telemetry_complete, false);
assert.ok(sGpuRun.attempts[0].telemetry?.missing_required_metrics.includes("gpu_util_pct"));
assert.ok(sGpuRun.attempts[0].telemetry?.missing_required_metrics.includes("vram_peak_bytes"));
report.checks.solverMissingGpuTelemetryIncomplete = {
  run_id: sGpuRun.lab_run_id,
  verdict: sGpuRun.verdict,
  physical_verification_passed: sGpuRun.attempts[0].result?.physical_verification_passed,
  missing_required_metrics: sGpuRun.attempts[0].telemetry?.missing_required_metrics,
};

// 6. UI interface_only PASS + trace.zip verification
const uiPassId = `s2-ui-only-pass-${suffix}`;
await createScenario({
  scenario_id: uiPassId,
  title: "Stage 2 UI Interface Only Pass",
  goal: "Execute Playwright test with @testlab/playwright and upload trace.zip.",
  mode: "ui",
  ui_scope: "interface_only",
  entrypoint_source: `
import { test } from "@testlab/playwright";

test("${uiPassId}", async ({ page, lab }) => {
  await test.step("s1", async () => {
    await page.goto("/");
    await page.getByTestId("action-under-test").click();
    await lab.check("a1");
  });
});
`.trimStart(),
  steps: [{ step_id: "s1", action: "Open neutral target app and click UI action." }],
  assertions: [
    {
      assertion_id: "a1",
      step_id: "s1",
      kind: "ui.text",
      locator: { test_id: "observed-result" },
      expected: "Operacja UI zakończona",
    },
  ],
});
const uiPassEnq = await enqueue({ scenario_id: uiPassId });
const uiPassRun = await waitForRunTerminal(uiPassEnq.lab_run_id);
assert.equal(uiPassRun.verdict, "passed", `Expected UI pass, got ${JSON.stringify(uiPassRun)}`);
const uiPassAtt = uiPassRun.attempts[0];
const traceRes = await fetch(`${baseUrl}/api/attempts/${uiPassAtt.attempt_id}/artifacts/trace.zip`);
assert.equal(traceRes.status, 200);
const traceBytes = new Uint8Array(await traceRes.arrayBuffer());
assert.ok(traceBytes.length > 100 && traceBytes[0] === 0x50 && traceBytes[1] === 0x4b, "trace.zip must be a valid ZIP");
report.checks.uiInterfaceOnlyPass = {
  run_id: uiPassRun.lab_run_id,
  verdict: uiPassRun.verdict,
  trace_zip_bytes: traceBytes.length,
  target_software_version: uiPassAtt.target_software_version,
};

// 7. UI interface_only INCOMPLETE (omitted assertion caught!)
const uiOmitId = `s2-ui-omit-${suffix}`;
await createScenario({
  scenario_id: uiOmitId,
  title: "Stage 2 UI Omitted Assertion Detection",
  goal: "Verify portal catches an omitted lab.check() call and refuses to pass.",
  mode: "ui",
  ui_scope: "interface_only",
  entrypoint_source: `
import { test } from "@testlab/playwright";

test("${uiOmitId}", async ({ page }) => {
  await test.step("s1", async () => {
    await page.goto("/");
    await page.getByTestId("action-under-test").click();
    // Deliberately omit lab.check("a1")!
  });
});
`.trimStart(),
  steps: [{ step_id: "s1", action: "Open neutral target app without invoking lab.check." }],
  assertions: [
    {
      assertion_id: "a1",
      step_id: "s1",
      kind: "ui.visible",
      locator: { test_id: "observed-result" },
      expected: true,
    },
  ],
});
const uiOmitEnq = await enqueue({ scenario_id: uiOmitId });
const uiOmitRun = await waitForRunTerminal(uiOmitEnq.lab_run_id);
assert.equal(uiOmitRun.verdict, "incomplete", `Expected omitted assertion incomplete, got ${JSON.stringify(uiOmitRun)}`);
assert.ok(uiOmitRun.attempts[0].result?.verification_reasons.includes("MISSING_ASSERTION_EVIDENCE"));
report.checks.uiOmittedAssertionIncomplete = {
  run_id: uiOmitRun.lab_run_id,
  verdict: uiOmitRun.verdict,
  reasons: uiOmitRun.attempts[0].result?.verification_reasons,
};

// 8. UI interface_and_solver PASS (UI triggers real solver execution + linked telemetry + trace.zip)
const uiSolverPassId = `s2-ui-solver-pass-${suffix}`;
await createScenario({
  scenario_id: uiSolverPassId,
  title: "Stage 2 UI + Solver Linked Pass",
  goal: "Verify UI click triggers real solver run, observer captures target_execution_id and telemetry.",
  mode: "ui",
  ui_scope: "interface_and_solver",
  entrypoint_source: `
import { test } from "@testlab/playwright";

test("${uiSolverPassId}", async ({ page, lab }) => {
  await test.step("s1", async () => {
    await page.goto("/");
    await page.getByTestId("run-solver-action").click();
    await lab.check("a1");
    await lab.check("a2");
  });
});
`.trimStart(),
  steps: [{ step_id: "s1", action: "Trigger real solver computation from UI and verify result." }],
  assertions: [
    {
      assertion_id: "a1",
      step_id: "s1",
      kind: "ui.text",
      locator: { test_id: "observed-result" },
      expected: "Obliczenie zakończone",
    },
    {
      assertion_id: "a2",
      step_id: "s1",
      kind: "solver.completed",
      expected_profile: "solver-cpu-default",
    },
  ],
});
const uiSolverPassEnq = await enqueue({ scenario_id: uiSolverPassId });
const uiSolverPassRun = await waitForRunTerminal(uiSolverPassEnq.lab_run_id);
assert.equal(uiSolverPassRun.verdict, "passed", `Expected UI+Solver pass, got ${JSON.stringify(uiSolverPassRun)}`);
const uiSolverAtt = uiSolverPassRun.attempts[0];
assert.ok(uiSolverAtt.target_execution_id?.startsWith("exec_ui_"));
const uiSolverTelRes = await fetch(`${baseUrl}/api/attempts/${uiSolverAtt.attempt_id}/artifacts/telemetry.jsonl`);
assert.equal(uiSolverTelRes.status, 200);
report.checks.uiAndSolverPass = {
  run_id: uiSolverPassRun.lab_run_id,
  verdict: uiSolverPassRun.verdict,
  target_execution_id: uiSolverAtt.target_execution_id,
  solver_duration_ms: uiSolverAtt.solver_duration_ms,
  artifacts: uiSolverAtt.artifacts.map((a) => a.relative_path),
};

// 9. UI interface_and_solver INCOMPLETE (UI does NOT trigger solver -> missing target_execution_id blocks pass!)
const uiSolverUnlinkedId = `s2-ui-solver-unlinked-${suffix}`;
await createScenario({
  scenario_id: uiSolverUnlinkedId,
  title: "Stage 2 UI + Solver Unlinked Blocked",
  goal: "Verify UI action without actual solver execution is blocked from passing.",
  mode: "ui",
  ui_scope: "interface_and_solver",
  entrypoint_source: `
import { test } from "@testlab/playwright";

test("${uiSolverUnlinkedId}", async ({ page, lab }) => {
  await test.step("s1", async () => {
    await page.goto("/");
    await page.getByTestId("fake-solver-action").click();
    await lab.check("a1");
  });
});
`.trimStart(),
  steps: [{ step_id: "s1", action: "Click fake UI button that does not start any solver." }],
  assertions: [
    {
      assertion_id: "a1",
      step_id: "s1",
      kind: "ui.visible",
      locator: { test_id: "observed-result" },
      expected: true,
    },
    { assertion_id: "a2", step_id: "s1", kind: "solver.completed" },
  ],
});
const uiUnlinkedEnq = await enqueue({ scenario_id: uiSolverUnlinkedId });
const uiUnlinkedRun = await waitForRunTerminal(uiUnlinkedEnq.lab_run_id);
assert.equal(uiUnlinkedRun.verdict, "incomplete", `Expected unlinked UI+Solver incomplete, got ${JSON.stringify(uiUnlinkedRun)}`);
assert.equal(uiUnlinkedRun.attempts[0].target_execution_id, null);
assert.ok(uiUnlinkedRun.attempts[0].result?.verification_reasons.some((r) => r.includes("MISSING_TARGET_EXECUTION_ID")));
report.checks.uiAndSolverUnlinkedBlocked = {
  run_id: uiUnlinkedRun.lab_run_id,
  verdict: uiUnlinkedRun.verdict,
  reasons: uiUnlinkedRun.attempts[0].result?.verification_reasons,
};

// 10. Anonymous worker claim rejected (401), cross-type token rejected (403), wrong worker mode rejected (400)
const anonClaim = await apiJson("POST", "/api/workers/claim", {
  worker_id: "runner-ui-1",
  worker_type: "runner-ui",
});
assert.equal(anonClaim.status, 401);

const spoofedTypeClaim = await apiJson(
  "POST",
  "/api/workers/claim",
  {
    worker_id: "runner-ui-1",
    worker_type: "runner-solver",
  },
  { Authorization: `Bearer ${uiWorkerToken}` },
);
assert.equal(spoofedTypeClaim.status, 403);

const wrongClaim = await apiJson(
  "POST",
  "/api/workers/claim",
  {
    worker_id: "runner-ui-1",
    worker_type: "runner-ui",
    supported_modes: ["solver_headless"],
  },
  { Authorization: `Bearer ${uiWorkerToken}` },
);
assert.equal(wrongClaim.status, 400);
report.checks.wrongWorkerModeRejected = {
  anonymousStatus: anonClaim.status,
  spoofedTypeStatus: spoofedTypeClaim.status,
  wrongModeStatus: wrongClaim.status,
};

// 11. Busy resource contention: second run stays queued with explicit wait_reason while first holds solver_compute
const sSlowId = `s2-solver-slow-${suffix}`;
await createScenario({
  scenario_id: sSlowId,
  title: "Stage 2 Solver Resource Contention",
  goal: "Verify busy solver_compute resource leaves second run queued with explicit wait_reason.",
  mode: "solver_headless",
  profile: "solver-cpu-default",
  entrypoint_source: makePythonScript(2.5, 4),
  steps: [{ step_id: "s1", action: "Hold solver_compute for 4 seconds." }],
  assertions: [
    { assertion_id: "a1", step_id: "s1", kind: "solver.completed" },
    {
      assertion_id: "a2",
      step_id: "s1",
      kind: "numeric.close",
      actual: { artifact: "result_summary.json", field: "scalar_value" },
      reference: { sha256: refSha, field: "scalar_value" },
      unit: "1",
      atol: 1e-4,
      rtol: 1e-4,
    },
  ],
});
const slow1 = await enqueue({ scenario_id: sSlowId });
const slow2 = await enqueue({ scenario_id: sSlowId });

// Wait until slow1 is claimed by runner-solver-1, then probe with a second solver worker
let observedWaitReason = null;
const contentionDeadline = Date.now() + 15_000;
while (Date.now() < contentionDeadline) {
  const r1 = (await apiJson("GET", `/api/runs/${slow1.lab_run_id}`)).data.run;
  if (r1.status === "running") {
    const blockedClaim = await apiJson(
      "POST",
      "/api/workers/claim",
      {
        worker_id: "runner-solver-1",
        worker_type: "runner-solver",
      },
      { Authorization: `Bearer ${solverWorkerToken}` },
    );
    assert.equal(blockedClaim.status, 204, "Solver worker must not claim second run while solver_compute is busy");
    const r2 = (await apiJson("GET", `/api/runs/${slow2.lab_run_id}`)).data.run;
    if (r2.status === "queued" && r2.attempts[0]?.wait_reason?.includes("solver_compute")) {
      observedWaitReason = r2.attempts[0].wait_reason;
      break;
    }
  }
  await new Promise((r) => setTimeout(r, 250));
}
assert.ok(observedWaitReason, "Expected explicit solver_compute wait_reason on queued second run");
const slow1Done = await waitForRunTerminal(slow1.lab_run_id);
const slow2Done = await waitForRunTerminal(slow2.lab_run_id);
assert.equal(slow1Done.verdict, "passed");
assert.equal(slow2Done.verdict, "passed");
report.checks.resourceContention = {
  run1: slow1Done.lab_run_id,
  run2: slow2Done.lab_run_id,
  observed_wait_reason: observedWaitReason,
  both_passed_sequentially: true,
};

console.log(JSON.stringify(report, null, 2));

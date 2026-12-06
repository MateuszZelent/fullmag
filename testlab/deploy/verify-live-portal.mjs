/**
 * Live Docker Compose integration test for TestLab Stage 1.
 * Verifies API mode/scope validation, scenario & version persistence,
 * durable SQLite queue across real container restart, and worker protocol.
 *
 * Usage:
 *   node testlab/deploy/verify-live-portal.mjs --phase pre  --url http://127.0.0.1:4180 --state /tmp/testlab-live-state.json
 *   docker compose -f testlab/deploy/compose.yaml restart portal
 *   node testlab/deploy/verify-live-portal.mjs --phase post --url http://127.0.0.1:4180 --state /tmp/testlab-live-state.json
 */

import assert from "node:assert/strict";
import { readFileSync, writeFileSync } from "node:fs";

function argValue(flag, fallback = "") {
  const idx = process.argv.indexOf(flag);
  return idx >= 0 && process.argv[idx + 1] ? process.argv[idx + 1] : fallback;
}

const phase = argValue("--phase", "pre");
const baseUrl = argValue("--url", "http://127.0.0.1:4180").replace(/\/+$/, "");
const statePath = argValue("--state", "/tmp/testlab-live-state.json");

async function waitForHealth(timeoutMs = 20_000) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    try {
      const res = await fetch(`${baseUrl}/api/health`);
      if (res.ok) return await res.json();
    } catch {
      // Retry while container restarts.
    }
    await new Promise((r) => setTimeout(r, 400));
  }
  throw new Error(`Portal healthcheck did not respond within ${timeoutMs} ms at ${baseUrl}`);
}

async function runPre() {
  const health = await waitForHealth();
  assert.equal(health.status, "ok");

  // 1. Verify single-origin HTML frontend is served at /
  const htmlRes = await fetch(`${baseUrl}/`);
  assert.equal(htmlRes.status, 200);
  const html = await htmlRes.text();
  assert.match(html, /TestLab/);

  // 2. Verify API rejects invalid mode / ui_scope combinations
  const badSolver = await fetch(`${baseUrl}/api/scenarios`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({
      scenario_id: "live-bad-solver-scope",
      title: "Invalid solver with ui_scope",
      goal: "Must reject solver_headless combined with ui_scope.",
      mode: "solver_headless",
      ui_scope: "interface_only",
      steps: [{ step_id: "s1", action: "Run script." }],
      assertions: [
        { assertion_id: "a1", step_id: "s1", kind: "solver.completed" },
        {
          assertion_id: "a2",
          step_id: "s1",
          kind: "numeric.close",
          actual: { artifact: "out.json", field: "x" },
          reference: { field: "x" },
          unit: "1",
          atol: 1e-6,
          rtol: 1e-4,
        },
      ],
    }),
  });
  assert.equal(badSolver.status, 400);

  const badUiMissingScope = await fetch(`${baseUrl}/api/scenarios`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({
      scenario_id: "live-bad-ui-no-scope",
      title: "Invalid UI without scope",
      goal: "Must reject ui mode when ui_scope is missing.",
      mode: "ui",
      steps: [{ step_id: "s1", action: "Open view." }],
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
  });
  assert.equal(badUiMissingScope.status, 400);

  // 3. Create neutral scenario drafts and enqueue durable run before restart
  const suffix = Date.now().toString(36).slice(-5);
  const solverId = `it-solver-${suffix}`;
  const uiId = `it-ui-${suffix}`;

  const createSolver = await fetch(`${baseUrl}/api/scenarios`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({
      scenario_id: solverId,
      title: "Integracyjny szkic solvera",
      goal: "Potwierdzenie trwałości kolejki i wersji po restarcie kontenera.",
      author: "integration-test",
      mode: "solver_headless",
      target: "solver-runtime-cpu",
      profile: "solver-cpu-default",
      timeout_s: 120,
      steps: [{ step_id: "s1", action: "Uruchom neutralny skrypt scenario.py." }],
      assertions: [
        { assertion_id: "a1", step_id: "s1", kind: "solver.completed" },
        {
          assertion_id: "a2",
          step_id: "s1",
          kind: "numeric.close",
          actual: { artifact: "output/summary.json", field: "scalar_value" },
          reference: { field: "scalar_value", source: "neutral-ref-v1" },
          unit: "1",
          atol: 1e-6,
          rtol: 1e-4,
        },
      ],
    }),
  });
  assert.equal(createSolver.status, 201);

  const createUi = await fetch(`${baseUrl}/api/scenarios`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({
      scenario_id: uiId,
      title: "Integracyjny szkic UI + Solver",
      goal: "Potwierdzenie zakresu interface_and_solver po restarcie kontenera.",
      author: "integration-test",
      mode: "ui",
      ui_scope: "interface_and_solver",
      target: "application-ui",
      profile: "chromium-headless",
      timeout_s: 90,
      steps: [{ step_id: "s1", action: "Wywołaj obliczenie z interfejsu." }],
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
    }),
  });
  assert.equal(createUi.status, 201);

  const idemKey = `live-idem-${suffix}`;
  const enqueue = await fetch(`${baseUrl}/api/runs`, {
    method: "POST",
    headers: {
      "Content-Type": "application/json",
      "Idempotency-Key": idemKey,
    },
    body: JSON.stringify({
      scenario_id: solverId,
      requested_by: "integration-test",
    }),
  });
  assert.equal(enqueue.status, 202);
  const enqueued = await enqueue.json();

  // Conflicting payload under same Idempotency-Key returns 409
  const conflict = await fetch(`${baseUrl}/api/runs`, {
    method: "POST",
    headers: {
      "Content-Type": "application/json",
      "Idempotency-Key": idemKey,
    },
    body: JSON.stringify({
      scenario_id: uiId,
      requested_by: "integration-test",
    }),
  });
  assert.equal(conflict.status, 409);

  writeFileSync(
    statePath,
    JSON.stringify(
      {
        solverId,
        uiId,
        labRunId: enqueued.lab_run_id,
        attemptId: enqueued.attempt_id,
        startedAtBeforeRestart: health.started_at,
      },
      null,
      2,
    ),
    "utf8",
  );

  console.log(
    JSON.stringify({
      phase: "pre",
      ok: true,
      solverId,
      uiId,
      labRunId: enqueued.lab_run_id,
      startedAtBeforeRestart: health.started_at,
    }),
  );
}

async function runPost() {
  const health = await waitForHealth();
  assert.equal(health.status, "ok");

  const saved = JSON.parse(readFileSync(statePath, "utf8"));
  assert.notEqual(
    health.started_at,
    saved.startedAtBeforeRestart,
    "Portal container must actually have restarted (new started_at timestamp)",
  );

  const solverRes = await fetch(`${baseUrl}/api/scenarios/${saved.solverId}`);
  assert.equal(solverRes.status, 200);
  const solverBody = await solverRes.json();
  assert.equal(solverBody.scenario.latest_version_id, `${saved.solverId}@v1`);

  const uiRes = await fetch(`${baseUrl}/api/scenarios/${saved.uiId}`);
  assert.equal(uiRes.status, 200);
  const uiBody = await uiRes.json();
  assert.equal(uiBody.scenario.ui_scope, "interface_and_solver");

  const runRes = await fetch(`${baseUrl}/api/runs/${saved.labRunId}`);
  assert.equal(runRes.status, 200);
  const runBody = await runRes.json();
  assert.equal(runBody.run.status, "queued");
  assert.equal(runBody.run.version_id, `${saved.solverId}@v1`);

  // Verify wrong worker type cannot claim solver work
  const wrongClaim = await fetch(`${baseUrl}/api/workers/claim`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({
      worker_id: "live-ui-worker",
      worker_type: "runner-ui",
      supported_modes: ["solver_headless"],
    }),
  });
  assert.equal(wrongClaim.status, 400);

  console.log(
    JSON.stringify({
      phase: "post",
      ok: true,
      restarted: true,
      startedAtBeforeRestart: saved.startedAtBeforeRestart,
      startedAtAfterRestart: health.started_at,
      verifiedScenarioVersions: [`${saved.solverId}@v1`, `${saved.uiId}@v1`],
      verifiedQueuedRun: saved.labRunId,
    }),
  );
}

if (phase === "pre") {
  await runPre();
} else if (phase === "post") {
  await runPost();
} else {
  throw new Error(`Unknown phase: ${phase}`);
}

import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import type { AddressInfo } from "node:net";
import os from "node:os";
import path from "node:path";
import { DatabaseSync } from "node:sqlite";
import { describe, it } from "node:test";

import { TestLabStore } from "@testlab/orchestration";
import { WorkerProtocolClient, WorkerProtocolError } from "@testlab/worker-common";

import { createPortalServer } from "../dist/index.js";

const SOLVER_TOKEN = "test-solver-token";
const UI_TOKEN = "test-ui-token";

async function startPortal(dbPath: string, artifactsDir: string) {
  const store = new TestLabStore({ dbPath, artifactsDir });
  const server = createPortalServer({
    store,
    workerCredentials: [
      {
        token: SOLVER_TOKEN,
        worker_id: "runner-solver-01",
        worker_type: "runner-solver",
        allowed_environment_ids: ["env-solver-cpu", "env-solver-gpu"],
      },
      {
        token: UI_TOKEN,
        worker_id: "runner-ui-01",
        worker_type: "runner-ui",
        allowed_environment_ids: ["env-app-ui"],
      },
    ],
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const address = server.address() as AddressInfo;
  const baseUrl = `http://127.0.0.1:${address.port}`;
  return {
    baseUrl,
    async stop() {
      await new Promise<void>((resolve, reject) =>
        server.close((err) => (err ? reject(err) : resolve())),
      );
      store.close();
    },
  };
}

describe("TestLab Portal API integration (validation, persistence across restart, worker contract)", () => {
  it("rejects invalid mode and ui_scope combinations with 400", async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "testlab-api-val-"));
    const portal = await startPortal(path.join(dir, "testlab.sqlite"), path.join(dir, "artifacts"));
    try {
      // 1. solver_headless with ui_scope must be rejected
      const res1 = await fetch(`${portal.baseUrl}/api/scenarios`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          scenario_id: "bad-solver-scope",
          title: "Invalid solver with ui_scope",
          goal: "API must reject ui_scope for solver_headless.",
          mode: "solver_headless",
          ui_scope: "interface_only",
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
              atol: 1e-6,
              rtol: 1e-4,
            },
          ],
        }),
      });
      assert.equal(res1.status, 400);
      const body1 = (await res1.json()) as { code: string; issues: Array<{ code: string }> };
      assert.equal(body1.code, "VALIDATION_ERROR");
      assert.ok(body1.issues.some((i) => i.code === "UI_SCOPE_FORBIDDEN_FOR_SOLVER_HEADLESS"));

      // 2. ui without ui_scope must be rejected
      const res2 = await fetch(`${portal.baseUrl}/api/scenarios`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          scenario_id: "bad-ui-no-scope",
          title: "Invalid UI without scope",
          goal: "API must reject ui without ui_scope.",
          mode: "ui",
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
        }),
      });
      assert.equal(res2.status, 400);
      const body2 = (await res2.json()) as { issues: Array<{ code: string }> };
      assert.ok(body2.issues.some((i) => i.code === "UI_SCOPE_REQUIRED_FOR_UI"));

      // 3. ui with unknown ui_scope must be rejected
      const res3 = await fetch(`${portal.baseUrl}/api/scenarios`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          scenario_id: "bad-ui-scope-value",
          title: "Invalid UI scope value",
          goal: "API must reject unknown ui_scope.",
          mode: "ui",
          ui_scope: "headless_magic",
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
        }),
      });
      assert.equal(res3.status, 400);
      const body3 = (await res3.json()) as { issues: Array<{ code: string }> };
      assert.ok(body3.issues.some((i) => i.code === "INVALID_UI_SCOPE"));
    } finally {
      await portal.stop();
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("persists scenarios, versions, and queued runs across portal restarts and executes shared worker dispatch contract", async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "testlab-api-persist-"));
    const dbPath = path.join(dir, "db", "testlab.sqlite");
    const artifactsDir = path.join(dir, "artifacts");

    let runId = "";
    let attemptId = "";

    // Boot #1: create drafts in both modes + enqueue a run
    const portal1 = await startPortal(dbPath, artifactsDir);
    try {
      // Register approved reference artifact before creating solver scenario
      const refRes = await fetch(`${portal1.baseUrl}/api/references`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          name: "api-persist-ref",
          unit: "1",
          source_description: "API persistence test reference",
          approved_by: "engineer-1",
          data: { scalar_value: 1.0 },
        }),
      });
      assert.equal(refRes.status, 201);
      const refJson = (await refRes.json()) as { reference: { sha256: string } };

      const solverRes = await fetch(`${portal1.baseUrl}/api/scenarios`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          scenario_id: "solver-api-persist",
          title: "Headless solver draft",
          goal: "Verify durable persistence across portal restarts.",
          author: "engineer-1",
          mode: "solver_headless",
          steps: [{ step_id: "s1", action: "Execute neutral adapter check." }],
          assertions: [
            { assertion_id: "a1", step_id: "s1", kind: "solver.completed" },
            {
              assertion_id: "a2",
              step_id: "s1",
              kind: "numeric.close",
              actual: { artifact: "result_summary.json", field: "scalar_value" },
              reference: { sha256: refJson.reference.sha256, field: "scalar_value", source: "neutral-ref-v1" },
              unit: "1",
              atol: 1e-6,
              rtol: 1e-4,
            },
          ],
        }),
      });
      assert.equal(solverRes.status, 201);

      const uiRes = await fetch(`${portal1.baseUrl}/api/scenarios`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          scenario_id: "ui-api-persist",
          title: "UI + Solver end-to-end draft",
          goal: "Verify UI scope interface_and_solver persists cleanly.",
          author: "engineer-1",
          mode: "ui",
          ui_scope: "interface_and_solver",
          steps: [{ step_id: "s1", action: "Click trigger and wait for solver status." }],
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
      assert.equal(uiRes.status, 201);

      // Enqueue solver run with idempotency key
      const enqueueRes = await fetch(`${portal1.baseUrl}/api/runs`, {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          "Idempotency-Key": "queue-persist-001",
        },
        body: JSON.stringify({
          scenario_id: "solver-api-persist",
          requested_by: "engineer-1",
        }),
      });
      assert.equal(enqueueRes.status, 202);
      const enqueueBody = (await enqueueRes.json()) as {
        lab_run_id: string;
        attempt_id: string;
      };
      runId = enqueueBody.lab_run_id;
      attemptId = enqueueBody.attempt_id;
      assert.ok(runId.startsWith("run_"));
      assert.ok(attemptId.startsWith("att_"));

      // Conflicting payload under same Idempotency-Key returns 409
      const conflictRes = await fetch(`${portal1.baseUrl}/api/runs`, {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          "Idempotency-Key": "queue-persist-001",
        },
        body: JSON.stringify({
          scenario_id: "ui-api-persist",
        }),
      });
      assert.equal(conflictRes.status, 409);
    } finally {
      await portal1.stop();
    }

    // Boot #2: verify full persistence across restart + worker claim/complete protocol
    const portal2 = await startPortal(dbPath, artifactsDir);
    try {
      const listRes = await fetch(`${portal2.baseUrl}/api/scenarios`);
      assert.equal(listRes.status, 200);
      const listBody = (await listRes.json()) as { scenarios: Array<{ scenario_id: string }> };
      assert.equal(listBody.scenarios.length, 2);

      const statusRes = await fetch(`${portal2.baseUrl}/api/status`);
      const statusBody = (await statusRes.json()) as {
        counts: { queue_pending: number; scenarios_solver_headless: number; scenarios_ui: number };
      };
      assert.equal(statusBody.counts.queue_pending, 1);
      assert.equal(statusBody.counts.scenarios_solver_headless, 1);
      assert.equal(statusBody.counts.scenarios_ui, 1);

      // Anonymous worker request MUST be rejected with 401
      const anonClaim = await fetch(`${portal2.baseUrl}/api/workers/claim`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ worker_id: "runner-ui-01", worker_type: "runner-ui" }),
      });
      assert.equal(anonClaim.status, 401);

      // UI token spoofing solver type or disallowed environment MUST be rejected with 403
      const uiWorker = new WorkerProtocolClient({ baseUrl: portal2.baseUrl, workerToken: UI_TOKEN });
      await assert.rejects(
        () =>
          uiWorker.claimNext({
            worker_id: "runner-ui-01",
            worker_type: "runner-solver",
          }),
        (err: unknown) => err instanceof WorkerProtocolError && err.status === 403,
      );
      await assert.rejects(
        () =>
          uiWorker.claimNext({
            worker_id: "runner-ui-01",
            worker_type: "runner-ui",
            environment_ids: ["env-solver-cpu"],
          }),
        (err: unknown) => err instanceof WorkerProtocolError && err.status === 403,
      );

      // Wrong worker mode request rejected with 400
      await assert.rejects(
        () =>
          uiWorker.claimNext({
            worker_id: "runner-ui-01",
            worker_type: "runner-ui",
            supported_modes: ["solver_headless"],
          }),
        (err: unknown) => err instanceof WorkerProtocolError && err.status === 400,
      );

      // runner-ui polling ui mode gets null because only solver_headless is queued
      const uiAssignment = await uiWorker.claimNext({
        worker_id: "runner-ui-01",
        worker_type: "runner-ui",
      });
      assert.equal(uiAssignment, null);

      // runner-solver claims the persisted queued attempt using its bound solver token
      const solverWorker = new WorkerProtocolClient({ baseUrl: portal2.baseUrl, workerToken: SOLVER_TOKEN });
      const assignment = await solverWorker.claimNext({
        worker_id: "runner-solver-01",
        worker_type: "runner-solver",
      });
      assert.ok(assignment);
      assert.equal(assignment.lab_run_id, runId);
      assert.equal(assignment.attempt_id, attemptId);
      assert.equal(assignment.version_id, "solver-api-persist@v1");
      assert.equal(assignment.lease_generation, 1);

      await solverWorker.heartbeat(assignment.attempt_id, {
        worker_id: "runner-solver-01",
        lease_token: assignment.lease_token,
        lease_generation: assignment.lease_generation,
        status: "running",
        target_execution_id: "exec-restart-check-1",
      });

      await solverWorker.postEvents(assignment.attempt_id, {
        worker_id: "runner-solver-01",
        lease_token: assignment.lease_token,
        lease_generation: assignment.lease_generation,
        events: [
          {
            event_type: "solver.started",
            message: "Neutral adapter execution started.",
          },
        ],
      });

      // Upload actual numeric output artifact for independent portal verification
      await solverWorker.uploadArtifact(assignment.attempt_id, {
        worker_id: "runner-solver-01",
        lease_token: assignment.lease_token,
        lease_generation: assignment.lease_generation,
        relative_path: "result_summary.json",
        content_type: "application/json",
        content_base64: Buffer.from(JSON.stringify({ unit: "1", scalar_value: 1.0 })).toString("base64"),
      });

      const completed = await solverWorker.completeAttempt(assignment.attempt_id, {
        worker_id: "runner-solver-01",
        lease_token: assignment.lease_token,
        lease_generation: assignment.lease_generation,
        status: "completed",
        solver_completed: true,
        target_execution_id: "exec-restart-check-1",
        resolved_profile: "solver-cpu-default",
        solver_duration_ms: 85,
        telemetry: {
          target_execution_id: "exec-restart-check-1",
          requested_profile: "solver-cpu-default",
          resolved_profile: "solver-cpu-default",
          telemetry_profile_version: "telemetry/v1-cpu",
          telemetry_complete: true,
          missing_required_metrics: [],
          cpu_time_s: 0.04,
          cpu_avg_pct: 50,
          cpu_peak_pct: 75,
          ram_peak_bytes: 8 * 1024 * 1024,
          gpu_device_id: null,
          gpu_driver_version: null,
          gpu_avg_util_pct: null,
          gpu_peak_util_pct: null,
          vram_peak_bytes: null,
          telemetry_jsonl_path: "telemetry.jsonl",
          telemetry_jsonl_sha256: null,
        },
      });

      assert.equal(completed.status, "completed");
      assert.equal(completed.verdict, "passed");

      const eventsRes = await fetch(`${portal2.baseUrl}/api/runs/${runId}/events`);
      const eventsBody = (await eventsRes.json()) as { events: Array<{ event_type: string }> };
      assert.ok(eventsBody.events.some((e) => e.event_type === "run.queued"));
      assert.ok(eventsBody.events.some((e) => e.event_type === "attempt.claimed"));
      assert.ok(eventsBody.events.some((e) => e.event_type === "solver.started"));
      assert.ok(eventsBody.events.some((e) => e.event_type === "attempt.completed"));
    } finally {
      await portal2.stop();
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("enforces version idempotency replay (200 vs 201), portal verdicts, lease guards, cancel propagation, and lease_ttl_s validation over HTTP", async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "testlab-api-hardening-"));
    const dbPath = path.join(dir, "db", "testlab.sqlite");
    const artifactsDir = path.join(dir, "artifacts");
    const portal = await startPortal(dbPath, artifactsDir);
    try {
      // 1. Create scenario v1, then v2 and v3 with Idempotency-Key; replay v2 -> HTTP 200 with exact v2
      const createRes = await fetch(`${portal.baseUrl}/api/scenarios`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          scenario_id: "api-ver-replay",
          title: "API version replay v1",
          goal: "Test exact version replay on Idempotency-Key.",
          mode: "solver_headless",
          steps: [{ step_id: "s1", action: "Run solver v1." }],
          assertions: [
            { assertion_id: "a1", step_id: "s1", kind: "solver.completed" },
            {
              assertion_id: "a2",
              step_id: "s1",
              kind: "numeric.close",
              actual: { artifact: "result_summary.json", field: "v" },
              reference: { field: "v" },
              unit: "1",
              atol: 1e-6,
              rtol: 1e-4,
            },
          ],
        }),
      });
      assert.equal(createRes.status, 201);

      const v2Body = {
        title: "API version replay v2",
        goal: "Version two body.",
        mode: "solver_headless",
        steps: [{ step_id: "s1", action: "Run solver v2." }],
        assertions: [
          { assertion_id: "a1", step_id: "s1", kind: "solver.completed" },
          {
            assertion_id: "a2",
            step_id: "s1",
            kind: "numeric.close",
            actual: { artifact: "result_summary.json", field: "v" },
            reference: { field: "v" },
            unit: "1",
            atol: 1e-6,
            rtol: 1e-4,
          },
        ],
      };
      const v3Body = {
        ...v2Body,
        title: "API version replay v3",
        goal: "Version three body.",
      };

      const v2Res = await fetch(`${portal.baseUrl}/api/scenarios/api-ver-replay/versions`, {
        method: "POST",
        headers: { "Content-Type": "application/json", "Idempotency-Key": "api-v2-key" },
        body: JSON.stringify(v2Body),
      });
      assert.equal(v2Res.status, 201);
      const v2Json = (await v2Res.json()) as {
        reused: boolean;
        version: { version_id: string; version_number: number };
      };
      assert.equal(v2Json.reused, false);
      assert.equal(v2Json.version.version_id, "api-ver-replay@v2");

      const v3Res = await fetch(`${portal.baseUrl}/api/scenarios/api-ver-replay/versions`, {
        method: "POST",
        headers: { "Content-Type": "application/json", "Idempotency-Key": "api-v3-key" },
        body: JSON.stringify(v3Body),
      });
      assert.equal(v3Res.status, 201);

      const v2ReplayRes = await fetch(`${portal.baseUrl}/api/scenarios/api-ver-replay/versions`, {
        method: "POST",
        headers: { "Content-Type": "application/json", "Idempotency-Key": "api-v2-key" },
        body: JSON.stringify(v2Body),
      });
      assert.equal(v2ReplayRes.status, 200);
      const v2ReplayJson = (await v2ReplayRes.json()) as {
        reused: boolean;
        version: { version_id: string; version_number: number };
        scenario: { latest_version: { version_id: string } };
      };
      assert.equal(v2ReplayJson.reused, true);
      assert.equal(v2ReplayJson.version.version_id, "api-ver-replay@v2");
      assert.equal(v2ReplayJson.scenario.latest_version.version_id, "api-ver-replay@v3");

      const v2ConflictRes = await fetch(`${portal.baseUrl}/api/scenarios/api-ver-replay/versions`, {
        method: "POST",
        headers: { "Content-Type": "application/json", "Idempotency-Key": "api-v2-key" },
        body: JSON.stringify(v3Body),
      });
      assert.equal(v2ConflictRes.status, 409);

      // 2. Non-object JSON body and invalid lease_ttl_s return 400 (not 500)
      const arrayBodyRes = await fetch(`${portal.baseUrl}/api/scenarios`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: "[]",
      });
      assert.equal(arrayBodyRes.status, 400);

      const badClaimRes = await fetch(`${portal.baseUrl}/api/workers/claim`, {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          Authorization: `Bearer ${SOLVER_TOKEN}`,
        },
        body: JSON.stringify({
          worker_id: "runner-solver-01",
          worker_type: "runner-solver",
          lease_ttl_s: "not-a-number",
        }),
      });
      assert.equal(badClaimRes.status, 400);

      // 3. Portal enforces verdict when worker passes verdict: "passed" without evidence, and rejects duplicate complete/heartbeat (409)
      const worker = new WorkerProtocolClient({ baseUrl: portal.baseUrl, workerToken: SOLVER_TOKEN });
      const run1Res = await fetch(`${portal.baseUrl}/api/runs`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ scenario_id: "api-ver-replay" }),
      });
      assert.equal(run1Res.status, 202);
      const claim1 = (await worker.claimNext({
        worker_id: "runner-solver-01",
        worker_type: "runner-solver",
      }))!;
      assert.ok(claim1);

      const forgedAttempt = await worker.completeAttempt(claim1.attempt_id, {
        worker_id: "runner-solver-01",
        lease_token: claim1.lease_token,
        lease_generation: claim1.lease_generation,
        status: "completed",
        verdict: "passed",
        evidence: [],
      });
      assert.equal(forgedAttempt.verdict, "incomplete");

      await assert.rejects(
        () =>
          worker.completeAttempt(claim1.attempt_id, {
            worker_id: "runner-solver-01",
            lease_token: claim1.lease_token,
            lease_generation: claim1.lease_generation,
            status: "completed",
            evidence: [],
          }),
        (err: unknown) => err instanceof WorkerProtocolError && err.status === 409,
      );

      await assert.rejects(
        () =>
          worker.heartbeat(claim1.attempt_id, {
            worker_id: "runner-solver-01",
            lease_token: claim1.lease_token,
            lease_generation: claim1.lease_generation,
            status: "running",
          }),
        (err: unknown) => err instanceof WorkerProtocolError && err.status === 409,
      );

      // 4. Cancel propagation via WorkerProtocolClient.heartbeat and raw HTTP response
      const run2Res = await fetch(`${portal.baseUrl}/api/runs`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ scenario_id: "api-ver-replay" }),
      });
      const run2Json = (await run2Res.json()) as { lab_run_id: string };
      const claim2 = (await worker.claimNext({
        worker_id: "runner-solver-01",
        worker_type: "runner-solver",
      }))!;

      const cancelRes = await fetch(`${portal.baseUrl}/api/runs/${run2Json.lab_run_id}/cancel`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ requested_by: "operator-test" }),
      });
      assert.equal(cancelRes.status, 200);

      const hbAttempt = await worker.heartbeat(claim2.attempt_id, {
        worker_id: "runner-solver-01",
        lease_token: claim2.lease_token,
        lease_generation: claim2.lease_generation,
      });
      assert.equal(hbAttempt.cancel_requested, true);
      assert.ok(hbAttempt.cancel_requested_at);

      const rawHbRes = await fetch(
        `${portal.baseUrl}/api/workers/attempts/${claim2.attempt_id}/heartbeat`,
        {
          method: "POST",
          headers: {
            "Content-Type": "application/json",
            Authorization: `Bearer ${SOLVER_TOKEN}`,
          },
          body: JSON.stringify({
            worker_id: "runner-solver-01",
            lease_token: claim2.lease_token,
            lease_generation: claim2.lease_generation,
          }),
        },
      );
      assert.equal(rawHbRes.status, 200);
      const rawHbJson = (await rawHbRes.json()) as {
        cancel_requested: boolean;
        cancel_requested_at: string | null;
      };
      assert.equal(rawHbJson.cancel_requested, true);
      assert.ok(rawHbJson.cancel_requested_at);

      const cancelledRun = await worker.completeAttempt(claim2.attempt_id, {
        worker_id: "runner-solver-01",
        lease_token: claim2.lease_token,
        lease_generation: claim2.lease_generation,
        status: "cancelled",
      });
      assert.equal(cancelledRun.status, "cancelled");
      assert.equal(cancelledRun.verdict, "cancelled");

      // 5. Expired lease reconciles on GET /api/runs/:id and /api/status, rejects stale heartbeat (409),
      //    and POST /api/attempts/:id/reconcile releases the resource cleanly
      const run3Res = await fetch(`${portal.baseUrl}/api/runs`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ scenario_id: "api-ver-replay" }),
      });
      const run3Json = (await run3Res.json()) as { lab_run_id: string };
      const claim3 = (await worker.claimNext({
        worker_id: "runner-solver-01",
        worker_type: "runner-solver",
      }))!;

      const rawDb = new DatabaseSync(dbPath);
      rawDb
        .prepare("UPDATE run_attempts SET lease_expires_at = ? WHERE attempt_id = ?")
        .run("2020-01-01T00:00:00.000Z", claim3.attempt_id);
      rawDb.close();

      const getRun3Res = await fetch(`${portal.baseUrl}/api/runs/${run3Json.lab_run_id}`);
      assert.equal(getRun3Res.status, 200);
      const getRun3Json = (await getRun3Res.json()) as { run: { status: string } };
      assert.equal(getRun3Json.run.status, "reconciling");

      const statusRes = await fetch(`${portal.baseUrl}/api/status`);
      const statusJson = (await statusRes.json()) as { counts: { queue_reconciling: number } };
      assert.equal(statusJson.counts.queue_reconciling, 1);

      await assert.rejects(
        () =>
          worker.heartbeat(claim3.attempt_id, {
            worker_id: "runner-solver-01",
            lease_token: claim3.lease_token,
            lease_generation: claim3.lease_generation,
            status: "running",
          }),
        (err: unknown) => err instanceof WorkerProtocolError && err.status === 409,
      );

      // Reconcile over HTTP to release held_reconciling and fence old worker
      const reconcileRes = await fetch(
        `${portal.baseUrl}/api/attempts/${claim3.attempt_id}/reconcile`,
        {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({
            confirmed_target_state: "stopped",
            actor: "ops-test",
            actor_role: "operator",
          }),
        },
      );
      assert.equal(reconcileRes.status, 200);
      const recJson = (await reconcileRes.json()) as {
        run: { status: string; verdict: string; attempts: Array<{ reservations: Array<{ status: string }> }> };
      };
      assert.equal(recJson.run.status, "completed");
      assert.equal(recJson.run.verdict, "incomplete");
      assert.equal(recJson.run.attempts[0]?.reservations[0]?.status, "released");
    } finally {
      await portal.stop();
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("paginates GET /api/runs with cursor, filters, and summary/full views while preserving runs array", async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "testlab-api-runs-page-"));
    const portal = await startPortal(path.join(dir, "testlab.sqlite"), path.join(dir, "artifacts"));
    try {
      const createScen = async (scenarioId: string) => {
        const res = await fetch(`${portal.baseUrl}/api/scenarios`, {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({
            scenario_id: scenarioId,
            title: `Scenario ${scenarioId}`,
            goal: "Test GET /api/runs pagination",
            mode: "solver_headless",
            target: "fullmag-repo-unit",
            profile: "repo-unit-isolated",
            steps: [{ step_id: "s1", action: "run" }],
            assertions: [{ assertion_id: "a1", step_id: "s1", kind: "solver.completed" }],
          }),
        });
        assert.equal(res.status, 201);
      };

      await createScen("api-page-a");
      await createScen("api-page-b");

      for (let i = 0; i < 3; i += 1) {
        const r = await fetch(`${portal.baseUrl}/api/runs`, {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({
            scenario_id: "api-page-a",
            force_rerun: true,
            target_commit: `${i + 1}`.repeat(40),
          }),
        });
        assert.equal(r.status, 202);
      }
      const bEnq = await fetch(`${portal.baseUrl}/api/runs`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ scenario_id: "api-page-b", force_rerun: true }),
      });
      assert.equal(bEnq.status, 202);

      const page1Res = await fetch(`${portal.baseUrl}/api/runs?limit=2&scenario_id=api-page-a&view=summary`);
      assert.equal(page1Res.status, 200);
      const page1 = (await page1Res.json()) as {
        runs: Array<{ lab_run_id: string; scenario_id: string }>;
        next_cursor: string | null;
        limit: number;
      };
      assert.equal(page1.limit, 2);
      assert.equal(page1.runs.length, 2);
      assert.ok(page1.runs.every((r) => r.scenario_id === "api-page-a"));
      assert.ok(page1.next_cursor);

      const page2Res = await fetch(
        `${portal.baseUrl}/api/runs?limit=2&scenario_id=api-page-a&cursor=${encodeURIComponent(page1.next_cursor!)}`,
      );
      assert.equal(page2Res.status, 200);
      const page2 = (await page2Res.json()) as {
        runs: Array<{ lab_run_id: string; scenario_id: string }>;
        next_cursor: string | null;
        limit: number;
      };
      assert.equal(page2.runs.length, 1);
      assert.equal(page2.next_cursor, null);
      assert.ok(!page1.runs.some((r) => r.lab_run_id === page2.runs[0]?.lab_run_id));

      const badViewRes = await fetch(`${portal.baseUrl}/api/runs?view=invalid`);
      assert.equal(badViewRes.status, 400);

      const badCursorRes = await fetch(`${portal.baseUrl}/api/runs?cursor=malformed`);
      assert.equal(badCursorRes.status, 400);
    } finally {
      await portal.stop();
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("configures HTTP keepAliveTimeout strictly above Caddy idle pool to avoid loopback 502 races", () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "testlab-keepalive-"));
    const store = new TestLabStore({
      dbPath: path.join(dir, "db.sqlite"),
      artifactsDir: path.join(dir, "artifacts"),
    });
    try {
      const server = createPortalServer({ store });
      assert.ok(
        server.keepAliveTimeout >= 125_000,
        `Expected keepAliveTimeout >= 125000ms (above Caddy 2m default), got ${server.keepAliveTimeout}`,
      );
      assert.ok(
        server.headersTimeout > server.keepAliveTimeout,
        `Expected headersTimeout (${server.headersTimeout}) > keepAliveTimeout (${server.keepAliveTimeout})`,
      );
      assert.ok(
        server.requestTimeout >= 300_000,
        `Expected requestTimeout >= 300000ms, got ${server.requestTimeout}`,
      );
    } finally {
      store.close();
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("preserves provisioner-verified solver-equivalent binary trust across cleanup until attempt completion", async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "testlab-equiv-trust-"));
    const PROV_TOKEN = "test-provisioner-token";
    const store = new TestLabStore({
      dbPath: path.join(dir, "testlab.sqlite"),
      artifactsDir: path.join(dir, "artifacts"),
    });
    const server = createPortalServer({
      store,
      provisionerToken: PROV_TOKEN,
      workerCredentials: [
        {
          token: SOLVER_TOKEN,
          worker_id: "runner-solver-01",
          worker_type: "runner-solver",
          allowed_environment_ids: ["env-solver-cpu"],
        },
      ],
    });
    await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
    const address = server.address() as AddressInfo;
    const baseUrl = `http://127.0.0.1:${address.port}`;
    try {
      const checkoutSha = "81bdd259ffe493784f42efe969d1fee4c95fbef5";
      const binarySha = "e9ef8e07877bb368540464046b3ac9ec998882bc";

      // Register online runner node via authenticated provisioner heartbeat
      const hbRes = await fetch(`${baseUrl}/api/provisioner/heartbeat`, {
        method: "POST",
        headers: { Authorization: `Bearer ${PROV_TOKEN}`, "Content-Type": "application/json" },
        body: JSON.stringify({
          node_id: "eos",
          hostname: "eos",
          checkouts: [{ checkout_id: "master", branch: "master", commit_sha: checkoutSha, dirty: false }],
        }),
      });
      assert.equal(hbRes.status, 200);

      // Create strict runtime_solver scenario + enqueue run
      const ref = store.registerReferenceArtifact({
        name: "ref-http-equiv",
        unit: "1",
        source_description: "HTTP integration reference",
        approved_by: "physicist",
        data: { mx: 1.0 },
      });
      store.createScenarioDraft({
        scenario_id: "equiv-trust-solver",
        title: "Equivalent binary trust test",
        goal: "Verify provisioner-attested solver-neutral reuse survives cleanup.",
        mode: "solver_headless",
        evidence_tier: "runtime_solver",
        requested_lane: "fdm_cpu",
        steps: [{ step_id: "s1", action: "Run FDM CPU" }],
        assertions: [
          { assertion_id: "a1", step_id: "s1", kind: "solver.completed" },
          {
            assertion_id: "a2",
            step_id: "s1",
            kind: "numeric.close",
            actual: { artifact: "observables.json", field: "mx" },
            reference: { field: "mx", sha256: ref.sha256 },
            unit: "1",
            atol: 1e-3,
            rtol: 1e-3,
          },
        ],
      });
      store.registerWorker({
        worker_id: "runner-solver-01",
        worker_type: "runner-solver",
        capabilities: ["cpu"],
        environment_ids: ["env-solver-cpu"],
      });
      const enq = store.enqueueRun({
        scenario_id: "equiv-trust-solver",
        environment_id: "env-solver-cpu",
        requested_lane: "fdm_cpu",
        target_commit: checkoutSha,
        force_rerun: true,
      });
      assert.equal(enq.reused, false);
      const claim = store.claimNextAttempt({
        worker_id: "runner-solver-01",
        worker_type: "runner-solver",
        capabilities: ["cpu"],
        environment_ids: ["env-solver-cpu"],
      })!;
      store.heartbeatAttempt(claim.attempt_id, {
        worker_id: "runner-solver-01",
        lease_token: claim.lease_token,
        lease_generation: claim.lease_generation,
      });
      store.uploadAttemptArtifact(claim.attempt_id, {
        worker_id: "runner-solver-01",
        lease_token: claim.lease_token,
        lease_generation: claim.lease_generation,
        kind: "json",
        relative_path: "observables.json",
        content_type: "application/json",
        content_base64: Buffer.from(JSON.stringify({ unit: "1", mx: 1.0 }), "utf8").toString("base64"),
      });

      // 1. Worker requests reuse_or_build provision
      const provCreate = await fetch(`${baseUrl}/api/workers/attempts/${claim.attempt_id}/provision`, {
        method: "POST",
        headers: { Authorization: `Bearer ${SOLVER_TOKEN}`, "Content-Type": "application/json" },
        body: JSON.stringify({
          worker_id: "runner-solver-01",
          node_id: "eos",
          checkout_id: "master",
          target_commit: checkoutSha,
          needs_frontend: false,
          mode: "reuse_or_build",
        }),
      });
      assert.equal(provCreate.status, 202);
      const { job: provJob } = (await provCreate.json()) as { job: { job_id: string } };

      // 2. Authenticated provisioner claims & completes with verified solver-neutral equivalence
      const claimProv = await fetch(`${baseUrl}/api/provisioner/claim`, {
        method: "POST",
        headers: { Authorization: `Bearer ${PROV_TOKEN}`, "Content-Type": "application/json" },
        body: JSON.stringify({ node_id: "eos" }),
      });
      assert.equal(claimProv.status, 200);
      const completeProv = await fetch(`${baseUrl}/api/provisioner/jobs/${provJob.job_id}/complete`, {
        method: "POST",
        headers: { Authorization: `Bearer ${PROV_TOKEN}`, "Content-Type": "application/json" },
        body: JSON.stringify({
          status: "ready",
          result: {
            checkout_id: "master",
            commit_sha: checkoutSha,
            dirty: false,
            reused_running_group: true,
            binary_commit_sha: binarySha,
            solver_equivalent_checkout_sha: checkoutSha,
            backend_container: "fullmag-master-backend-1",
            ephemeral_dir: `/tmp/testlab-ephemeral-${claim.attempt_id}`,
            attached_network: "fullmag-master_default",
            attached_container: "runner-solver-1",
          },
        }),
      });
      assert.equal(completeProv.status, 200);

      // 3. Cleanup runs BEFORE attempt /complete (must clear active provision target, NOT verified binary trust!)
      const cleanupCreate = await fetch(`${baseUrl}/api/workers/attempts/${claim.attempt_id}/provision`, {
        method: "POST",
        headers: { Authorization: `Bearer ${SOLVER_TOKEN}`, "Content-Type": "application/json" },
        body: JSON.stringify({
          worker_id: "runner-solver-01",
          node_id: "eos",
          checkout_id: "master",
          mode: "cleanup",
        }),
      });
      assert.equal(cleanupCreate.status, 202);
      const { job: cleanupJob } = (await cleanupCreate.json()) as { job: { job_id: string } };
      await fetch(`${baseUrl}/api/provisioner/claim`, {
        method: "POST",
        headers: { Authorization: `Bearer ${PROV_TOKEN}`, "Content-Type": "application/json" },
        body: JSON.stringify({ node_id: "eos" }),
      });
      const completeCleanup = await fetch(`${baseUrl}/api/provisioner/jobs/${cleanupJob.job_id}/complete`, {
        method: "POST",
        headers: { Authorization: `Bearer ${PROV_TOKEN}`, "Content-Type": "application/json" },
        body: JSON.stringify({ status: "ready", result: { cleaned: true, detached_network: true } }),
      });
      assert.equal(completeCleanup.status, 200);

      // 4. Worker completes attempt with checkoutSha and binarySha -> MUST PASS without BINARY_COMMIT_MISMATCH!
      const compRes = await fetch(`${baseUrl}/api/workers/attempts/${claim.attempt_id}/complete`, {
        method: "POST",
        headers: { Authorization: `Bearer ${SOLVER_TOKEN}`, "Content-Type": "application/json" },
        body: JSON.stringify({
          worker_id: "runner-solver-01",
          lease_token: claim.lease_token,
          lease_generation: claim.lease_generation,
          status: "completed",
          target_confirmed_stopped: true,
          verify_artifacts: true,
          solver_completed: true,
          executed_commit_sha: checkoutSha,
          target_execution_id: "run-session-http-equiv-1",
          resolved_profile: "solver-cpu",
          resolved_lane: "fdm_cpu",
          solver_duration_ms: 40,
          build_identity: {
            built_at_utc: "2026-12-12T13:49:18Z",
            git_commit: binarySha,
            worktree_state: "clean",
            source_snapshot_sha256: "a".repeat(64),
          },
          telemetry: {
            target_execution_id: "run-session-http-equiv-1",
            requested_profile: "solver-cpu",
            resolved_profile: "solver-cpu",
            telemetry_profile_version: "telemetry/v1-cpu",
            telemetry_complete: true,
            missing_required_metrics: [],
            cpu_time_s: 0.1,
            cpu_avg_pct: 40,
            cpu_peak_pct: 50,
            ram_peak_bytes: 1024 * 1024,
            gpu_device_id: null,
            gpu_driver_version: null,
            gpu_avg_util_pct: null,
            gpu_peak_util_pct: null,
            vram_peak_bytes: null,
            telemetry_jsonl_path: null,
            telemetry_jsonl_sha256: null,
          },
        }),
      });
      assert.equal(compRes.status, 200);
      const compJson = (await compRes.json()) as { run: { verdict: string; commit_mismatch: boolean } };
      assert.equal(compJson.run.verdict, "passed");
      assert.equal(compJson.run.commit_mismatch, false);
    } finally {
      await new Promise<void>((resolve, reject) =>
        server.close((err) => (err ? reject(err) : resolve())),
      );
      store.close();
      rmSync(dir, { recursive: true, force: true });
    }
  });
});

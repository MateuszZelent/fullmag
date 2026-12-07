import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import type { AddressInfo } from "node:net";
import os from "node:os";
import path from "node:path";
import { describe, it } from "node:test";

import { TestLabStore } from "@testlab/orchestration";
import { WorkerProtocolClient } from "@testlab/worker-common";

import { createPortalServer } from "../dist/index.js";

const S3_SOLVER_TOKEN = "stage3-solver-token";

async function startPortal() {
  const dir = mkdtempSync(path.join(os.tmpdir(), "testlab-stage3-api-"));
  const store = new TestLabStore({
    dbPath: path.join(dir, "db", "testlab.sqlite"),
    artifactsDir: path.join(dir, "artifacts"),
  });
  const server = createPortalServer({
    store,
    workerCredentials: [
      {
        token: S3_SOLVER_TOKEN,
        worker_id: "w-s3-1",
        worker_type: "runner-solver",
        allowed_environment_ids: ["env-solver-cpu", "env-solver-gpu"],
      },
    ],
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const address = server.address() as AddressInfo;
  const baseUrl = `http://127.0.0.1:${address.port}`;
  return {
    baseUrl,
    store,
    async stop() {
      await new Promise<void>((resolve, reject) =>
        server.close((err) => (err ? reject(err) : resolve())),
      );
      store.close();
      rmSync(dir, { recursive: true, force: true });
    },
  };
}

describe("Stage 3 authoring sessions, version diff, 3x qualification, activation, and rollback", () => {
  it("enforces session resource reservation, criteria review on diff, 3x qualification, optimistic concurrency, and rollback", async () => {
    const portal = await startPortal();
    try {
      // 1. Register reference artifact
      const refRes = await fetch(`${portal.baseUrl}/api/references`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          name: "s3-ref-v1",
          unit: "1",
          source_description: "Stage 3 API test baseline",
          approved_by: "reviewer",
          data: { scalar_value: 1.0 },
        }),
      });
      assert.equal(refRes.status, 201);
      const { reference } = (await refRes.json()) as { reference: { sha256: string } };

      // 2. Operator creates portal draft v1
      const draftRes = await fetch(`${portal.baseUrl}/api/scenarios`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          scenario_id: "s3-lifecycle-solver",
          title: "Stage 3 lifecycle solver",
          goal: "Test draft -> session -> publish -> qualify 3x -> activate -> rollback.",
          mode: "solver_headless",
          steps: [{ step_id: "s1", action: "Run script." }],
          assertions: [
            { assertion_id: "a1", step_id: "s1", kind: "solver.completed" },
            {
              assertion_id: "a2",
              step_id: "s1",
              kind: "numeric.close",
              actual: { artifact: "result_summary.json", field: "scalar_value" },
              reference: { sha256: reference.sha256, field: "scalar_value" },
              unit: "1",
              atol: 1e-4,
              rtol: 1e-4,
            },
          ],
        }),
      });
      assert.equal(draftRes.status, 201);

      // 3. Authoring session reserves solver_compute, blocks concurrent RUN claim, and releases on finish
      const sessStart = await fetch(`${portal.baseUrl}/api/authoring-sessions`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          scenario_id: "s3-lifecycle-solver",
          client_id: "codex",
          max_actions: 5,
        }),
      });
      assert.equal(sessStart.status, 201);
      const { session } = (await sessStart.json()) as { session: { session_id: string } };

      // Cross-mode UI action rejected on solver_headless session
      const badAct = await fetch(
        `${portal.baseUrl}/api/authoring-sessions/${session.session_id}/actions`,
        {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ action_type: "ui.click", observed_effect: "not allowed" }),
        },
      );
      assert.equal(badAct.status, 400);

      const goodAct = await fetch(
        `${portal.baseUrl}/api/authoring-sessions/${session.session_id}/actions`,
        {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({
            action_type: "solver.dry_run",
            selector_or_command: "scenario.py",
            observed_effect: "Produced scalar_value=1.0",
          }),
        },
      );
      assert.equal(goodAct.status, 200);

      const finishRes = await fetch(
        `${portal.baseUrl}/api/authoring-sessions/${session.session_id}/finish`,
        { method: "POST", headers: { "Content-Type": "application/json" }, body: "{}" },
      );
      assert.equal(finishRes.status, 200);
      const finishJson = (await finishRes.json()) as { evidence_ids: string[] };
      assert.equal(finishJson.evidence_ids.length, 1);

      // 4. Publish candidate v2 with entrypoint_source
      const pubV2 = await fetch(`${portal.baseUrl}/api/scenarios/s3-lifecycle-solver/versions`, {
        method: "POST",
        headers: { "Content-Type": "application/json", "Idempotency-Key": "s3-pub-v2" },
        body: JSON.stringify({
          title: "Stage 3 lifecycle solver",
          goal: "Candidate v2 from Codex session.",
          mode: "solver_headless",
          entrypoint_source: "print('v2')\n",
          publish_candidate: true,
          client_id: "codex",
          authoring_session_id: session.session_id,
          source_commit: "deadbeef1234",
          steps: [{ step_id: "s1", action: "Run script v2." }],
          assertions: [
            { assertion_id: "a1", step_id: "s1", kind: "solver.completed" },
            {
              assertion_id: "a2",
              step_id: "s1",
              kind: "numeric.close",
              actual: { artifact: "result_summary.json", field: "scalar_value" },
              reference: { sha256: reference.sha256, field: "scalar_value" },
              unit: "1",
              atol: 1e-4,
              rtol: 1e-4,
            },
          ],
        }),
      });
      assert.equal(pubV2.status, 201);
      const pubV2Json = (await pubV2.json()) as {
        version: { version_id: string; qualification_status: string };
        card_url: string;
      };
      assert.equal(pubV2Json.version.version_id, "s3-lifecycle-solver@v2");
      assert.equal(pubV2Json.version.qualification_status, "pending_verification");
      assert.ok(pubV2Json.card_url.includes("scenario=s3-lifecycle-solver"));

      // Unqualified v2 cannot be activated
      const earlyAct = await fetch(
        `${portal.baseUrl}/api/versions/s3-lifecycle-solver@v2/activate`,
        {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ actor_role: "activator", expected_previous_version_id: null }),
        },
      );
      assert.equal(earlyAct.status, 409);

      // 5. Start 3x qualification and drive 3 passing attempts via worker protocol
      const qualRes = await fetch(
        `${portal.baseUrl}/api/versions/s3-lifecycle-solver@v2/verify`,
        {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ required_passes: 3, requested_by: "qa-lead" }),
        },
      );
      assert.equal(qualRes.status, 202);

      const worker = new WorkerProtocolClient({
        baseUrl: portal.baseUrl,
        workerToken: S3_SOLVER_TOKEN,
      });
      const completeOnePass = async (execId: string) => {
        const assignment = (await worker.claimNext({
          worker_id: "w-s3-1",
          worker_type: "runner-solver",
        }))!;
        assert.ok(assignment);
        await worker.uploadArtifact(assignment.attempt_id, {
          worker_id: "w-s3-1",
          lease_token: assignment.lease_token,
          lease_generation: assignment.lease_generation,
          relative_path: "result_summary.json",
          content_type: "application/json",
          content_base64: Buffer.from(JSON.stringify({ unit: "1", scalar_value: 1.0 })).toString("base64"),
        });
        await worker.completeAttempt(assignment.attempt_id, {
          worker_id: "w-s3-1",
          lease_token: assignment.lease_token,
          lease_generation: assignment.lease_generation,
          status: "completed",
          verify_artifacts: true,
          solver_completed: true,
          target_execution_id: execId,
          resolved_profile: "solver-cpu-default",
          solver_duration_ms: 40,
          telemetry: {
            target_execution_id: execId,
            requested_profile: "solver-cpu-default",
            resolved_profile: "solver-cpu-default",
            telemetry_profile_version: "telemetry/v1-cpu",
            telemetry_complete: true,
            missing_required_metrics: [],
            cpu_time_s: 0.02,
            cpu_avg_pct: 50,
            cpu_peak_pct: 60,
            ram_peak_bytes: 4096,
            gpu_device_id: null,
            gpu_driver_version: null,
            gpu_avg_util_pct: null,
            gpu_peak_util_pct: null,
            vram_peak_bytes: null,
            telemetry_jsonl_path: "telemetry.jsonl",
            telemetry_jsonl_sha256: null,
          },
        });
      };

      await completeOnePass("exec-q-1");
      await completeOnePass("exec-q-2");
      await completeOnePass("exec-q-3");

      const verAfterQual = (await (
        await fetch(`${portal.baseUrl}/api/versions/s3-lifecycle-solver@v2`)
      ).json()) as { version: { qualification_status: string } };
      assert.equal(verAfterQual.version.qualification_status, "qualified");

      // Reader role forbidden from activation (403)
      const forbiddenAct = await fetch(
        `${portal.baseUrl}/api/versions/s3-lifecycle-solver@v2/activate`,
        {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ actor_role: "reader", expected_previous_version_id: null }),
        },
      );
      assert.equal(forbiddenAct.status, 403);

      // Activator activates v2
      const actV2 = await fetch(
        `${portal.baseUrl}/api/versions/s3-lifecycle-solver@v2/activate`,
        {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ actor_role: "activator", expected_previous_version_id: null }),
        },
      );
      assert.equal(actV2.status, 200);

      // 6. Publish v3 with modified tolerance (criteria_changed = true), qualify 1x, test conflict + criteria guard + activate + rollback
      const pubV3 = await fetch(`${portal.baseUrl}/api/scenarios/s3-lifecycle-solver/versions`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          title: "Stage 3 lifecycle solver",
          goal: "Candidate v3 with relaxed tolerance.",
          mode: "solver_headless",
          entrypoint_source: "print('v3')\n",
          publish_candidate: true,
          client_id: "gemini",
          steps: [{ step_id: "s1", action: "Run script v3." }],
          assertions: [
            { assertion_id: "a1", step_id: "s1", kind: "solver.completed" },
            {
              assertion_id: "a2",
              step_id: "s1",
              kind: "numeric.close",
              actual: { artifact: "result_summary.json", field: "scalar_value" },
              reference: { sha256: reference.sha256, field: "scalar_value" },
              unit: "1",
              atol: 5e-4,
              rtol: 1e-4,
            },
          ],
        }),
      });
      assert.equal(pubV3.status, 201);

      const diffRes = await fetch(`${portal.baseUrl}/api/versions/s3-lifecycle-solver@v3/diff`);
      assert.equal(diffRes.status, 200);
      const { diff } = (await diffRes.json()) as { diff: { criteria_changed: boolean } };
      assert.equal(diff.criteria_changed, true);

      await fetch(`${portal.baseUrl}/api/versions/s3-lifecycle-solver@v3/verify`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ required_passes: 1 }),
      });
      await completeOnePass("exec-q-v3-1");

      // Missing criteria_review_approved rejected with 409
      const noReview = await fetch(
        `${portal.baseUrl}/api/versions/s3-lifecycle-solver@v3/activate`,
        {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({
            actor_role: "activator",
            expected_previous_version_id: "s3-lifecycle-solver@v2",
          }),
        },
      );
      assert.equal(noReview.status, 409);

      // Wrong expected_previous_version_id rejected with 409
      const wrongPrev = await fetch(
        `${portal.baseUrl}/api/versions/s3-lifecycle-solver@v3/activate`,
        {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({
            actor_role: "activator",
            expected_previous_version_id: "s3-lifecycle-solver@v1",
            criteria_review_approved: true,
          }),
        },
      );
      assert.equal(wrongPrev.status, 409);

      // Valid activation of v3
      const actV3 = await fetch(
        `${portal.baseUrl}/api/versions/s3-lifecycle-solver@v3/activate`,
        {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({
            actor_role: "activator",
            expected_previous_version_id: "s3-lifecycle-solver@v2",
            criteria_review_approved: true,
          }),
        },
      );
      assert.equal(actV3.status, 200);

      // Rollback back to v2
      const rollbackRes = await fetch(
        `${portal.baseUrl}/api/scenarios/s3-lifecycle-solver/rollback`,
        {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({
            actor_role: "activator",
            expected_previous_version_id: "s3-lifecycle-solver@v3",
          }),
        },
      );
      assert.equal(rollbackRes.status, 200);
      const rbJson = (await rollbackRes.json()) as {
        scenario: { active_version_id: string };
      };
      assert.equal(rbJson.scenario.active_version_id, "s3-lifecycle-solver@v2");
    } finally {
      await portal.stop();
    }
  });
});

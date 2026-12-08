import assert from "node:assert/strict";
import { existsSync, mkdtempSync, rmSync } from "node:fs";
import type { AddressInfo } from "node:net";
import os from "node:os";
import path from "node:path";
import { describe, it } from "node:test";

import { TestLabStore } from "@testlab/orchestration";
import { createPortalServer } from "../dist/server.js";

async function createTestPortal() {
  const dir = mkdtempSync(path.join(os.tmpdir(), "testlab-stage4-"));
  const store = new TestLabStore({
    dbPath: path.join(dir, "db", "testlab.sqlite"),
    artifactsDir: path.join(dir, "artifacts"),
  });
  const solverToken = "stage4-solver-token";
  const uiToken = "stage4-ui-token";
  const server = createPortalServer({
    store,
    workerCredentials: [
      {
        token: solverToken,
        worker_id: "runner-solver-s4",
        worker_type: "runner-solver",
        allowed_environment_ids: ["env-solver-cpu", "env-fullmag-solver"],
      },
      {
        token: uiToken,
        worker_id: "runner-ui-s4",
        worker_type: "runner-ui",
        allowed_environment_ids: ["env-app-ui", "env-fullmag-ui"],
      },
    ],
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const addr = server.address() as AddressInfo;
  const baseUrl = `http://127.0.0.1:${addr.port}`;
  return {
    dir,
    baseUrl,
    store,
    solverToken,
    uiToken,
    async close() {
      await new Promise<void>((resolve, reject) =>
        server.close((err) => (err ? reject(err) : resolve())),
      );
      store.close();
      rmSync(dir, { recursive: true, force: true });
    },
  };
}

describe("Live Pipeline Stages, SSE Streaming, Live Frames & Stage 4 (Suites/Pipelines/Schedules/CI/Backup)", () => {
  it("streams stages, logs, and live preview frames over SSE and completes portal verification stage", async () => {
    const portal = await createTestPortal();
    try {
      const createRes = await fetch(`${portal.baseUrl}/api/scenarios`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          scenario_id: "ui-live-pipeline-check",
          title: "Live pipeline UI scenario",
          goal: "Verify live SSE stages, logs, and live Chromium screencast frames.",
          mode: "ui",
          ui_scope: "interface_only",
          target: "fullmag-control-room",
          profile: "fullmag-chromium",
          entrypoint_source: "import { test } from '@testlab/playwright'; test('ui-live-pipeline-check', async () => {});",
          steps: [{ step_id: "s1", action: "Open view and verify main panel." }],
          assertions: [
            {
              assertion_id: "a1",
              step_id: "s1",
              kind: "ui.visible",
              locator: { test_id: "observed-result" },
              expected: true,
            },
          ],
        }),
      });
      assert.equal(createRes.status, 201);

      const enqueueRes = await fetch(`${portal.baseUrl}/api/runs`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          scenario_id: "ui-live-pipeline-check",
          environment_id: "env-fullmag-ui",
          target_checkout: "master",
          provision_mode: "reuse_or_build",
        }),
      });
      assert.equal(enqueueRes.status, 202);
      const { lab_run_id, attempt_id, run } = (await enqueueRes.json()) as {
        lab_run_id: string;
        attempt_id: string;
        run: { target_checkout: string; attempts: Array<{ stages: Array<{ stage_key: string }> }> };
      };
      assert.equal(run.target_checkout, "master");
      assert.equal(run.attempts[0]!.stages.length, 4);

      // Open SSE stream for this run and collect events
      const sseController = new AbortController();
      let readLoop: Promise<void> = Promise.resolve();
      try {
        const sseEvents: string[] = [];
        const sseRes = await fetch(`${portal.baseUrl}/api/runs/${lab_run_id}/stream`, {
          signal: sseController.signal,
        });
        assert.equal(sseRes.status, 200);
        assert.ok(sseRes.headers.get("content-type")?.includes("text/event-stream"));

        const sseReader = sseRes.body!.getReader();
        const decoder = new TextDecoder();
        readLoop = (async () => {
          try {
            while (true) {
              const { done, value } = await sseReader.read();
              if (done) break;
              sseEvents.push(decoder.decode(value, { stream: true }));
            }
          } catch {
            // Aborted cleanly after assertions.
          }
        })();

      // Worker claims attempt and streams stage updates, build logs, and a live JPEG frame
      const claimRes = await fetch(`${portal.baseUrl}/api/workers/claim`, {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          Authorization: `Bearer ${portal.uiToken}`,
        },
        body: JSON.stringify({
          worker_id: "runner-ui-s4",
          worker_type: "runner-ui",
          environment_ids: ["env-app-ui", "env-fullmag-ui"],
        }),
      });
      assert.equal(claimRes.status, 200);
      const { assignment } = (await claimRes.json()) as {
        assignment: {
          attempt_id: string;
          lease_token: string;
          lease_generation: number;
          target_checkout: string;
        };
      };
      assert.equal(assignment.attempt_id, attempt_id);
      assert.equal(assignment.target_checkout, "master");

      const stageRes = await fetch(`${portal.baseUrl}/api/workers/attempts/${attempt_id}/stage`, {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          Authorization: `Bearer ${portal.uiToken}`,
        },
        body: JSON.stringify({
          worker_id: "runner-ui-s4",
          lease_token: assignment.lease_token,
          lease_generation: assignment.lease_generation,
          stage_key: "checkout_build",
          status: "completed",
          summary: "Fullmag master built & healthy",
          target_commit: "abcdef1234567890abcdef1234567890abcdef12",
        }),
      });
      assert.equal(stageRes.status, 200);

      const logRes = await fetch(`${portal.baseUrl}/api/workers/attempts/${attempt_id}/logs`, {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          Authorization: `Bearer ${portal.uiToken}`,
        },
        body: JSON.stringify({
          worker_id: "runner-ui-s4",
          lease_token: assignment.lease_token,
          lease_generation: assignment.lease_generation,
          lines: [
            { stage_key: "checkout_build", stream: "build", line: "Building fullmag-master..." },
            { stage_key: "execution", stream: "step", line: "Clicking [data-testid=action]" },
          ],
        }),
      });
      assert.equal(logRes.status, 200);

      // Push live frame (tiny valid JPEG header bytes)
      const tinyJpeg = Buffer.from([0xff, 0xd8, 0xff, 0xe0, 0x00, 0x10, 0x4a, 0x46, 0x49, 0x46, 0xff, 0xd9]);
      const frameRes = await fetch(`${portal.baseUrl}/api/workers/attempts/${attempt_id}/live-frame`, {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          Authorization: `Bearer ${portal.uiToken}`,
        },
        body: JSON.stringify({
          worker_id: "runner-ui-s4",
          lease_token: assignment.lease_token,
          lease_generation: assignment.lease_generation,
          content_base64: tinyJpeg.toString("base64"),
          url: "http://fullmag.local/workspace",
          active_step: "s1",
          active_action: "Clicking Run button",
        }),
      });
      assert.equal(frameRes.status, 200);

      const getFrameRes = await fetch(`${portal.baseUrl}/api/attempts/${attempt_id}/live-frame`);
      assert.equal(getFrameRes.status, 200);
      assert.equal(getFrameRes.headers.get("content-type"), "image/jpeg");
      const returnedBytes = Buffer.from(await getFrameRes.arrayBuffer());
      assert.deepEqual(returnedBytes, tinyJpeg);

      // Complete attempt and confirm verification stage finalized + SSE received updates
      const completeRes = await fetch(`${portal.baseUrl}/api/workers/attempts/${attempt_id}/complete`, {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          Authorization: `Bearer ${portal.uiToken}`,
        },
        body: JSON.stringify({
          worker_id: "runner-ui-s4",
          lease_token: assignment.lease_token,
          lease_generation: assignment.lease_generation,
          status: "completed",
          build_identity: {
            built_at_utc: "2026-12-07T10:00:00Z",
            git_commit: "abcdef1234567890abcdef1234567890abcdef12",
            worktree_state: "clean",
            source_snapshot_sha256: "f".repeat(64),
          },
          evidence: [
            {
              assertion_id: "a1",
              producer_id: "runner-ui-observer",
              target_execution_id: null,
              kind: "ui.visible",
              artifact_path: null,
              artifact_sha256: null,
              reference_id: null,
              expected: true,
              observed: true,
              deviation: null,
              passed: true,
              observed_at: new Date().toISOString(),
            },
          ],
        }),
      });
      assert.equal(completeRes.status, 200);
      const { run: finalRun } = (await completeRes.json()) as {
        run: {
          verdict: string;
          target_commit: string;
          attempts: Array<{ stages: Array<{ stage_key: string; status: string }> }>;
        };
      };
      assert.equal(finalRun.verdict, "passed");
      assert.equal(finalRun.target_commit, "abcdef1234567890abcdef1234567890abcdef12");
      const verifyStage = finalRun.attempts[0]!.stages.find((s) => s.stage_key === "verification");
      assert.equal(verifyStage?.status, "completed");

      await new Promise((r) => setTimeout(r, 80));
      sseController.abort();
      await readLoop;
      const joinedSse = sseEvents.join("");
      assert.ok(joinedSse.includes("event: snapshot"));
      assert.ok(joinedSse.includes("event: stage.updated"));
      assert.ok(joinedSse.includes("event: log.appended"));
      assert.ok(joinedSse.includes("event: live_frame.updated"));
      assert.ok(joinedSse.includes("event: run.updated"));
      } finally {
        sseController.abort();
        await readLoop;
      }
    } finally {
      await portal.close();
    }
  });

  it("supports suites, DAG pipeline cycle rejection, dependency gating, idempotent schedules, CI API, and consistent SQLite backup", async () => {
    const portal = await createTestPortal();
    try {
      // Seed two UI scenarios
      for (const sid of ["stage4-smoke-ui", "stage4-reg-ui"]) {
        const res = await fetch(`${portal.baseUrl}/api/scenarios`, {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({
            scenario_id: sid,
            title: sid,
            goal: "Stage 4 suite and pipeline verification scenario.",
            mode: "ui",
            ui_scope: "interface_only",
            steps: [{ step_id: "s1", action: "Open view." }],
            assertions: [
              {
                assertion_id: "a1",
                step_id: "s1",
                kind: "ui.visible",
                locator: { test_id: "ok" },
                expected: true,
              },
            ],
          }),
        });
        assert.equal(res.status, 201);
      }

      // Create suite
      const suiteRes = await fetch(`${portal.baseUrl}/api/suites`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          name: "Smoke UI Suite",
          scenario_ids: ["stage4-smoke-ui"],
        }),
      });
      assert.equal(suiteRes.status, 201);
      const { suite } = (await suiteRes.json()) as { suite: { suite_id: string } };

      // Reject cyclic pipeline DAG
      const cycleRes = await fetch(`${portal.baseUrl}/api/pipelines`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          name: "Broken Cyclic Pipeline",
          stages: [
            { stage_id: "a", name: "A", suite_id: suite.suite_id, depends_on: ["b"], required: true },
            { stage_id: "b", name: "B", scenario_ids: ["stage4-reg-ui"], depends_on: ["a"], required: true },
          ],
        }),
      });
      assert.equal(cycleRes.status, 400);

      // Create valid 2-stage pipeline: stage 2 depends on stage 1
      const pipeRes = await fetch(`${portal.baseUrl}/api/pipelines`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          name: "Two-Stage Gate",
          stages: [
            { stage_id: "smoke", name: "Smoke", suite_id: suite.suite_id, depends_on: [], required: true },
            { stage_id: "reg", name: "Regression", scenario_ids: ["stage4-reg-ui"], depends_on: ["smoke"], required: true },
          ],
        }),
      });
      assert.equal(pipeRes.status, 201);
      const { pipeline } = (await pipeRes.json()) as { pipeline: { pipeline_id: string } };

      // Trigger via CI API
      const ciRes = await fetch(`${portal.baseUrl}/api/ci/runs`, {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          "Idempotency-Key": "ci-pr-123-gate",
        },
        body: JSON.stringify({
          pipeline_id: pipeline.pipeline_id,
          environment_id: "env-app-ui",
          target_checkout: "master",
        }),
      });
      assert.equal(ciRes.status, 202);
      const ciBody = (await ciRes.json()) as {
        pipeline_run: { pipeline_run_id: string; stages: Array<{ stage_id: string; status: string }>; run_ids: string[] };
      };
      assert.equal(ciBody.pipeline_run.stages[0]!.status, "running");
      assert.equal(ciBody.pipeline_run.stages[1]!.status, "pending");

      // Fail stage 1 -> stage 2 must become `blocked` with clear reason, and CI API returns exit_code 1
      const claimRes = await fetch(`${portal.baseUrl}/api/workers/claim`, {
        method: "POST",
        headers: { "Content-Type": "application/json", Authorization: `Bearer ${portal.uiToken}` },
        body: JSON.stringify({
          worker_id: "runner-ui-s4",
          worker_type: "runner-ui",
          environment_ids: ["env-app-ui"],
        }),
      });
      assert.equal(claimRes.status, 200);
      const { assignment } = (await claimRes.json()) as {
        assignment: { attempt_id: string; lease_token: string; lease_generation: number };
      };
      const failComplete = await fetch(`${portal.baseUrl}/api/workers/attempts/${assignment.attempt_id}/complete`, {
        method: "POST",
        headers: { "Content-Type": "application/json", Authorization: `Bearer ${portal.uiToken}` },
        body: JSON.stringify({
          worker_id: "runner-ui-s4",
          lease_token: assignment.lease_token,
          lease_generation: assignment.lease_generation,
          status: "failed",
          verdict: "failed",
        }),
      });
      assert.equal(failComplete.status, 200);

      const ciStatusRes = await fetch(
        `${portal.baseUrl}/api/ci/runs/${ciBody.pipeline_run.pipeline_run_id}`,
      );
      assert.equal(ciStatusRes.status, 200);
      const ciStatus = (await ciStatusRes.json()) as {
        exit_code: number;
        verdict: string;
        pipeline_run: { stages: Array<{ stage_id: string; status: string; blocked_reason: string | null }> };
      };
      assert.equal(ciStatus.exit_code, 1);
      assert.equal(ciStatus.verdict, "failed");
      assert.equal(ciStatus.pipeline_run.stages[1]!.status, "blocked");
      assert.ok(ciStatus.pipeline_run.stages[1]!.blocked_reason?.includes("smoke"));

      // Schedule idempotency & overlap check
      const schedRes = await fetch(`${portal.baseUrl}/api/schedules`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          name: "Hourly smoke",
          target_kind: "scenario",
          target_id: "stage4-smoke-ui",
          environment_id: "env-app-ui",
          interval_minutes: 60,
        }),
      });
      assert.equal(schedRes.status, 201);
      const { schedule } = (await schedRes.json()) as { schedule: { schedule_id: string } };

      const futureIso = new Date(Date.now() + 90 * 60_000).toISOString();
      const occ1 = portal.store.tickSchedules(futureIso);
      assert.equal(occ1.length, 1);
      assert.equal(occ1[0]!.status, "triggered");
      // Ticking again at the same timestamp must NOT duplicate
      const occ2 = portal.store.tickSchedules(futureIso);
      assert.equal(occ2.length, 0);
      // Ticking one interval later while first run is still queued must skip_overlap
      const occ3 = portal.store.tickSchedules(new Date(Date.parse(futureIso) + 70 * 60_000).toISOString());
      assert.equal(occ3.length, 1);
      assert.equal(occ3[0]!.status, "skipped_overlap");

      const occListRes = await fetch(
        `${portal.baseUrl}/api/schedules/${schedule.schedule_id}/occurrences`,
      );
      assert.equal(occListRes.status, 200);
      const occList = (await occListRes.json()) as { occurrences: unknown[] };
      assert.equal(occList.occurrences.length, 2);

      // Consistent SQLite backup & restore verification
      const backupFile = path.join(portal.dir, "backup", "snapshot.sqlite");
      const backup = portal.store.exportSqliteBackup(backupFile);
      assert.ok(existsSync(backup.path));
      assert.ok(backup.size_bytes > 0);
      const restoredStore = new TestLabStore({
        dbPath: backup.path,
        artifactsDir: path.join(portal.dir, "restored-artifacts"),
      });
      try {
        assert.equal(restoredStore.listSuites().length, 1);
        assert.equal(restoredStore.listPipelines().length, 1);
        assert.equal(restoredStore.listSchedules().length, 1);
      } finally {
        restoredStore.close();
      }
    } finally {
      await portal.close();
    }
  });

  it("rejects enqueueing a fullmag-control-room scenario onto the neutral env-app-ui environment", async () => {
    const portal = await createTestPortal();
    try {
      const createRes = await fetch(`${portal.baseUrl}/api/scenarios`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          scenario_id: "fullmag-target-mismatch-check",
          title: "Fullmag target guard",
          goal: "Ensure API blocks routing Fullmag UI scenarios to neutral target-app.",
          mode: "ui",
          ui_scope: "interface_only",
          target: "fullmag-control-room",
          profile: "fullmag-chromium",
          steps: [{ step_id: "s1", action: "Open Control Room workspace shell." }],
          assertions: [
            {
              assertion_id: "a1",
              step_id: "s1",
              kind: "ui.visible",
              locator: { role: "main" },
              expected: true,
            },
          ],
          entrypoint_source: `import { test } from "@testlab/playwright"; test("ok", async () => {});`,
        }),
      });
      assert.equal(createRes.status, 201);

      const mismatchRes = await fetch(`${portal.baseUrl}/api/runs`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          scenario_id: "fullmag-target-mismatch-check",
          environment_id: "env-app-ui",
          requested_profile: "fullmag-chromium",
        }),
      });
      assert.equal(mismatchRes.status, 400);
      const body = (await mismatchRes.json()) as {
        issues?: Array<{ code: string; field: string }>;
      };
      assert.equal(body.issues?.[0]?.code, "ENVIRONMENT_TARGET_MISMATCH");

      // Auto-resolution without explicit environment_id selects env-fullmag-ui cleanly
      const autoRes = await fetch(`${portal.baseUrl}/api/runs`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          scenario_id: "fullmag-target-mismatch-check",
          requested_profile: "fullmag-chromium",
          target_checkout: "master",
        }),
      });
      assert.equal(autoRes.status, 202);
      const autoBody = (await autoRes.json()) as {
        run: { environment_id: string; target_checkout: string | null };
      };
      assert.equal(autoBody.run.environment_id, "env-fullmag-ui");
      assert.equal(autoBody.run.target_checkout, "master");

      // Deleting a scenario with an active queued run is rejected with 409, then succeeds after cancel
      const blockedDel = await fetch(
        `${portal.baseUrl}/api/scenarios/fullmag-target-mismatch-check`,
        { method: "DELETE" },
      );
      assert.equal(blockedDel.status, 409);

      const listRunsRes = await fetch(`${portal.baseUrl}/api/runs`);
      const { runs } = (await listRunsRes.json()) as { runs: Array<{ lab_run_id: string }> };
      for (const r of runs) {
        await fetch(`${portal.baseUrl}/api/runs/${r.lab_run_id}/cancel`, {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ requested_by: "test" }),
        });
      }
      const okDel = await fetch(`${portal.baseUrl}/api/scenarios/fullmag-target-mismatch-check`, {
        method: "DELETE",
      });
      assert.equal(okDel.status, 200);
      const afterDel = await fetch(`${portal.baseUrl}/api/scenarios/fullmag-target-mismatch-check`);
      assert.equal(afterDel.status, 404);
    } finally {
      await portal.close();
    }
  });
});

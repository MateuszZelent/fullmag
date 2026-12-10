import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import type { AddressInfo } from "node:net";
import os from "node:os";
import path from "node:path";
import { describe, it } from "node:test";

import { TestLabStore } from "@testlab/orchestration";

import { createPortalServer } from "../dist/index.js";

describe("FullMagValid cross-developer deduplication & GitHub Issues automation over HTTP", () => {
  it("deduplicates runs via /api/runs and /api/runs/check-cache and auto-creates/updates/closes GitHub Issues without duplicates", async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-dedup-gh-"));
    const store = new TestLabStore({
      dbPath: path.join(dir, "fmv.sqlite"),
      artifactsDir: path.join(dir, "artifacts"),
    });

    const ghCalls: Array<{ method: string; url: string; body: Record<string, unknown> }> = [];
    const mockFetch: typeof fetch = async (input, init) => {
      const url = String(input);
      const method = (init?.method ?? "GET").toUpperCase();
      const body = init?.body ? (JSON.parse(String(init.body)) as Record<string, unknown>) : {};
      ghCalls.push({ method, url, body });

      if (method === "POST" && url === "https://api.github.com/repos/MateuszZelent/fullmag/issues") {
        return new Response(
          JSON.stringify({
            number: 801,
            html_url: "https://github.com/MateuszZelent/fullmag/issues/801",
            state: "open",
          }),
          { status: 201, headers: { "Content-Type": "application/json" } },
        );
      }
      if (method === "POST" && url.endsWith("/issues/801/comments")) {
        return new Response(JSON.stringify({ id: 9001 }), {
          status: 201,
          headers: { "Content-Type": "application/json" },
        });
      }
      if (method === "PATCH" && url.endsWith("/issues/801")) {
        return new Response(
          JSON.stringify({
            number: 801,
            html_url: "https://github.com/MateuszZelent/fullmag/issues/801",
            state: "closed",
          }),
          { status: 200, headers: { "Content-Type": "application/json" } },
        );
      }
      if (method === "GET" && url.includes("/compare/")) {
        return new Response(
          JSON.stringify({
            status: "ahead",
            ahead_by: 1,
            behind_by: 0,
            files: [{ filename: "crates/fullmag-engine/src/llg.rs" }],
          }),
          { status: 200, headers: { "Content-Type": "application/json" } },
        );
      }
      throw new Error(`Unexpected mockFetch ${method} ${url}`);
    };

    const ref = store.registerReferenceArtifact({
      name: "ref-demag-gh",
      unit: "T",
      source_description: "Analytical",
      approved_by: "dev-a",
      data: { kzz: -1.0 },
    });
    store.createScenarioDraft({
      scenario_id: "mx3-gh-regression",
      title: "Demag GH regression check",
      goal: "Check dedup and auto GitHub Issues",
      author: "dev-a",
      mode: "solver_headless",
      target: "fullmag-solver",
      profile: "fullmag-solver-cpu",
      timeout_s: 120,
      steps: [{ step_id: "run", action: "Compute demag" }],
      assertions: [
        { assertion_id: "ok", step_id: "run", kind: "solver.completed" },
        {
          assertion_id: "kzz",
          step_id: "run",
          kind: "numeric.close",
          actual: { artifact: "result_summary.json", field: "kzz" },
          reference: { field: "kzz", source: "analytical", sha256: ref.sha256 },
          unit: "T",
          atol: 1e-4,
          rtol: 1e-4,
        },
      ],
    });

    const WORKER_TOKEN = "solver-tok-gh";
    const server = createPortalServer({
      store,
      publicOrigin: "https://valid.fullmag.mzelent.pl:8443",
      workerCredentials: [
        {
          token: WORKER_TOKEN,
          worker_id: "solver-1",
          worker_type: "runner-solver",
          allowed_environment_ids: ["env-fullmag-solver"],
        },
      ],
      githubIssues: {
        token: "github_pat_mock",
        repo: "MateuszZelent/fullmag",
        autoBranches: ["master", "main"],
        autoCloseOnPass: true,
        labels: ["fullmagvalid", "regression"],
      },
      fetchImpl: mockFetch,
    });

    await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
    const port = (server.address() as AddressInfo).port;
    const base = `http://127.0.0.1:${port}`;

    const runWithValue = async (commit: string, dirty: boolean, kzzValue: number, force = false) => {
      const enqRes = await fetch(`${base}/api/runs`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          scenario_id: "mx3-gh-regression",
          environment_id: "env-fullmag-solver",
          target_checkout: "master",
          target_commit: commit,
          target_dirty: dirty,
          force_rerun: force,
          requested_by: "dev-a",
        }),
      });
      const enq = (await enqRes.json()) as { lab_run_id: string; dedup_status: string };
      if (enq.dedup_status !== "executed") return enq;

      await fetch(`${base}/api/workers/register`, {
        method: "POST",
        headers: { "Content-Type": "application/json", Authorization: `Bearer ${WORKER_TOKEN}` },
        body: JSON.stringify({
          worker_id: "solver-1",
          worker_type: "runner-solver",
          environment_ids: ["env-fullmag-solver"],
        }),
      });
      const claimRes = await fetch(`${base}/api/workers/claim`, {
        method: "POST",
        headers: { "Content-Type": "application/json", Authorization: `Bearer ${WORKER_TOKEN}` },
        body: JSON.stringify({
          worker_id: "solver-1",
          worker_type: "runner-solver",
          environment_ids: ["env-fullmag-solver"],
        }),
      });
      const { assignment } = (await claimRes.json()) as {
        assignment: { attempt_id: string; lease_token: string; lease_generation: number };
      };
      await fetch(`${base}/api/workers/attempts/${assignment.attempt_id}/artifacts`, {
        method: "POST",
        headers: { "Content-Type": "application/json", Authorization: `Bearer ${WORKER_TOKEN}` },
        body: JSON.stringify({
          worker_id: "solver-1",
          lease_token: assignment.lease_token,
          lease_generation: assignment.lease_generation,
          relative_path: "result_summary.json",
          content_type: "application/json",
          content_base64: Buffer.from(JSON.stringify({ unit: "T", kzz: kzzValue })).toString("base64"),
        }),
      });
      const targetExecutionId = `fullmag-run-${assignment.attempt_id}`;
      const completed = await fetch(`${base}/api/workers/attempts/${assignment.attempt_id}/complete`, {
        method: "POST",
        headers: { "Content-Type": "application/json", Authorization: `Bearer ${WORKER_TOKEN}` },
        body: JSON.stringify({
          worker_id: "solver-1",
          lease_token: assignment.lease_token,
          lease_generation: assignment.lease_generation,
          status: "completed",
          verify_artifacts: true,
          solver_completed: true,
          target_execution_id: targetExecutionId,
          resolved_profile: "fullmag-solver-cpu",
          resolved_lane: "fdm_cpu",
          build_identity: {
            built_at_utc: "2026-12-07T10:00:00Z",
            git_commit: commit,
            worktree_state: dirty ? "dirty" : "clean",
            source_snapshot_sha256: "e".repeat(64),
          },
          solver_duration_ms: 50,
          telemetry: {
            target_execution_id: targetExecutionId,
            requested_profile: "fullmag-solver-cpu",
            resolved_profile: "fullmag-solver-cpu",
            telemetry_profile_version: "telemetry/v1-cpu",
            telemetry_complete: true,
            missing_required_metrics: [],
            cpu_time_s: 0.05,
            cpu_avg_pct: 40,
            cpu_peak_pct: 60,
            ram_peak_bytes: 32 * 1024 * 1024,
            gpu_device_id: null,
            gpu_driver_version: null,
            gpu_avg_util_pct: null,
            gpu_peak_util_pct: null,
            vram_peak_bytes: null,
            telemetry_jsonl_path: "telemetry.jsonl",
            telemetry_jsonl_sha256: null,
          },
        }),
      });
      assert.equal(completed.status, 200, await completed.text());
      return enq;
    };

    try {
      const commit1 = "1".repeat(40);
      const commit2 = "2".repeat(40);
      const commit3 = "3".repeat(40);

      // 1. Dirty failure MUST NOT auto-create a GitHub Issue.
      await runWithValue(commit1, true, -0.5);
      assert.equal(ghCalls.length, 0);

      // 2. Clean master failure on commit1 auto-creates Issue #801.
      const run1 = await runWithValue(commit1, false, -0.5);
      assert.equal(ghCalls.length, 1);
      assert.equal(ghCalls[0]?.method, "POST");
      assert.ok(ghCalls[0]?.url.endsWith("/issues"));

      // 3. Batch cache lookup confirms commit1 is cached while commit2 is miss.
      const cacheRes = await fetch(`${base}/api/runs/check-cache`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          items: [
            { scenario_id: "mx3-gh-regression", target_commit: commit1, target_dirty: false },
            { scenario_id: "mx3-gh-regression", target_commit: commit2, target_dirty: false },
          ],
        }),
      });
      assert.equal(cacheRes.status, 200);
      const cacheBody = (await cacheRes.json()) as {
        results: Array<{ status: string; existing_run: { lab_run_id: string } | null }>;
      };
      assert.equal(cacheBody.results[0]?.status, "cache_hit");
      assert.equal(cacheBody.results[0]?.existing_run?.lab_run_id, run1.lab_run_id);
      assert.equal(cacheBody.results[1]?.status, "miss");

      // 4. Second clean master failure on commit2 COMMENTS on #801 instead of creating duplicate Issue!
      await runWithValue(commit2, false, -0.4);
      assert.equal(ghCalls.length, 2);
      assert.equal(ghCalls[1]?.method, "POST");
      assert.ok(ghCalls[1]?.url.endsWith("/issues/801/comments"));

      // 5. Clean master PASS on commit3 posts recovery comment AND auto-closes #801!
      await runWithValue(commit3, false, -1.0);
      const issueMutations = ghCalls.filter((c) => c.method !== "GET");
      assert.equal(issueMutations.length, 4);
      assert.equal(issueMutations[2]?.method, "POST");
      assert.ok(issueMutations[2]?.url.endsWith("/issues/801/comments"));
      assert.equal(issueMutations[3]?.method, "PATCH");
      assert.ok(issueMutations[3]?.url.endsWith("/issues/801"));
      assert.equal(issueMutations[3]?.body.state, "closed");
    } finally {
      server.close();
      store.close();
      rmSync(dir, { recursive: true, force: true });
    }
  });
});

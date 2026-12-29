import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import type { AddressInfo } from "node:net";
import os from "node:os";
import path from "node:path";
import { describe, it } from "node:test";

import type { ProvisionJobRecord, ProvisionSlotRecord } from "@testlab/contracts";
import { TestLabStore } from "@testlab/orchestration";
import * as portalApi from "../dist/index.js";

const { createPortalServer } = portalApi;

describe("SQLite-persisted 4-lane provision_jobs queue, Hub restart survival & lease expiry", () => {
  it("prioritizes fast_rpc > cleanup/reconcile > build_up, survives portal server restart, and spawns reconcile on expired build_up lease", async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-prov-q-"));
    const dbPath = path.join(dir, "hub.sqlite");
    const artifactsDir = path.join(dir, "artifacts");
    let store = new TestLabStore({ dbPath, artifactsDir });

    const buildJob = store.enqueueProvisionJob({
      node_id: "eos",
      lane: "build_up",
      priority: 50,
      slot_id: "valid-slot-1",
      requested_commit_sha: "a".repeat(40),
      payload: { mode: "reuse_or_build", needs_frontend: false },
    });
    const cleanupJob = store.enqueueProvisionJob({
      node_id: "eos",
      lane: "cleanup",
      priority: 100,
      slot_id: "valid-slot-2",
      payload: { mode: "cleanup", ephemeral_dir: "/tmp/testlab-ephemeral-1" },
    });
    const fastRpcJob = store.enqueueProvisionJob({
      node_id: "eos",
      lane: "fast_rpc",
      priority: 200,
      payload: { rpc_kind: "git_diff_files", base_sha: "a".repeat(40), head_sha: "b".repeat(40) },
    });

    // Claim order across all lanes must strictly follow priority: fast_rpc (200) -> cleanup (100) -> build_up (50)
    const c1 = store.claimNextProvisionJob({
      node_id: "eos",
      lanes: ["fast_rpc", "cleanup", "reconcile", "build_up"],
      claimed_by: "prov-eos",
      lease_ttl_s: 30,
    });
    assert.equal(c1?.job_id, fastRpcJob.job_id);
    assert.equal(c1?.status, "claimed");
    assert.equal(c1?.attempt_count, 1);

    const c2 = store.claimNextProvisionJob({
      node_id: "eos",
      lanes: ["fast_rpc", "cleanup", "reconcile"],
      claimed_by: "prov-eos",
      lease_ttl_s: 60,
    });
    assert.equal(c2?.job_id, cleanupJob.job_id);

    const c3 = store.claimNextProvisionJob({
      node_id: "eos",
      lanes: ["build_up"],
      claimed_by: "prov-eos",
      lease_ttl_s: 1,
    });
    assert.equal(c3?.job_id, buildJob.job_id);

    // Close and reopen TestLabStore + HTTP server to simulate Windows Hub restart mid-build
    store.close();
    store = new TestLabStore({ dbPath, artifactsDir });
    const server = createPortalServer({ store, provisionerToken: "prov-tok" });
    await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
    const base = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;

    try {
      const hbRes = await fetch(`${base}/api/provisioner/jobs/${cleanupJob.job_id}/heartbeat`, {
        method: "POST",
        headers: { "Content-Type": "application/json", Authorization: "Bearer prov-tok" },
        body: JSON.stringify({ claimed_by: "prov-eos", lease_ttl_s: 60 }),
      });
      assert.equal(hbRes.status, 200);

      // Advance past buildJob's 1s lease -> expireStaleProvisionLeases marks it failed and spawns a reconcile job on valid-slot-1
      const futureIso = new Date(Date.now() + 5_000).toISOString();
      const expired = store.expireStaleProvisionLeases(futureIso);
      assert.equal(expired.expired_jobs.length, 1);
      assert.equal(expired.expired_jobs[0]?.job_id, buildJob.job_id);
      assert.equal(expired.expired_jobs[0]?.status, "failed");
      assert.equal(expired.expired_jobs[0]?.error_code, "PROVISIONER_LEASE_EXPIRED");
      assert.equal(expired.spawned_reconcile_jobs.length, 1);
      assert.equal(expired.spawned_reconcile_jobs[0]?.lane, "reconcile");
      assert.equal(expired.spawned_reconcile_jobs[0]?.priority, 100);
      assert.equal(expired.spawned_reconcile_jobs[0]?.slot_id, "valid-slot-1");
    } finally {
      server.closeAllConnections();
      server.close();
      store.close();
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("supports long-poll claim wait_ms wakeup via store.subscribe, heartbeat log_lines streaming, lease validation, and complete", async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-prov-lp-"));
    const store = new TestLabStore({
      dbPath: path.join(dir, "hub.sqlite"),
      artifactsDir: path.join(dir, "artifacts"),
    });
    const server = createPortalServer({ store, provisionerToken: "prov-tok" });
    await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
    const base = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
    const provHeaders = {
      "Content-Type": "application/json",
      Authorization: "Bearer prov-tok",
    };

    try {
      // Create a real attempt so heartbeat log_lines stream into attempt_logs (stream = 'build')
      store.createScenarioDraft({
        scenario_id: "prov-log-test",
        title: "Provisioner Log Stream Test",
        goal: "Verify heartbeat log_lines append to attempt_logs as build stream.",
        mode: "solver_headless",
        target: "fullmag-solver",
        profile: "fullmag-fdm-cpu",
        entrypoint_source: "print('ok')\n",
        steps: [{ step_id: "s1", action: "Run" }],
        assertions: [
          { assertion_id: "a1", step_id: "s1", kind: "solver.completed" },
          {
            assertion_id: "a2",
            step_id: "s1",
            kind: "numeric.close",
            actual: { artifact: "observables.json", field: "mx" },
            reference: { field: "mx" },
            expected_value: 0,
            atol: 1e-3,
            rtol: 0,
            unit: "1",
          },
        ],
      });
      const enqueuedRun = store.enqueueRun({
        scenario_id: "prov-log-test",
        environment_id: "env-fullmag-solver",
      });
      const attemptId = enqueuedRun.run.attempts[0]!.attempt_id;

      // 1. Long-poll times out with 204 when no job arrives within wait_ms
      const emptyRes = await fetch(`${base}/api/provisioner/claim`, {
        method: "POST",
        headers: provHeaders,
        body: JSON.stringify({
          node_id: "eos",
          claimed_by: "prov-eos",
          lanes: ["fast_rpc", "cleanup"],
          wait_ms: 80,
        }),
      });
      assert.equal(emptyRes.status, 204);

      // 2. Long-poll wakes up immediately when matching lane job is enqueued
      const startMs = Date.now();
      const pendingClaim = fetch(`${base}/api/provisioner/claim?lanes=cleanup,reconcile&wait_ms=5000`, {
        method: "POST",
        headers: provHeaders,
        body: JSON.stringify({ node_id: "eos", claimed_by: "prov-eos", lease_ttl_s: 90 }),
      });

      await new Promise((r) => setTimeout(r, 40));
      // Enqueue non-matching lane first (build_up) -> must NOT wake the cleanup/reconcile claimer
      const buildJob = store.enqueueProvisionJob({
        attempt_id: attemptId,
        node_id: "eos",
        lane: "build_up",
        slot_id: "valid-slot-1",
        payload: { mode: "reuse_or_build" },
      });
      await new Promise((r) => setTimeout(r, 30));
      const cleanupJob = store.enqueueProvisionJob({
        attempt_id: attemptId,
        node_id: "eos",
        lane: "cleanup",
        slot_id: "valid-slot-1",
        payload: { mode: "cleanup" },
      });

      const claimRes = await pendingClaim;
      const elapsedMs = Date.now() - startMs;
      assert.equal(claimRes.status, 200);
      assert.ok(elapsedMs < 2000, `expected fast wakeup via store.subscribe, took ${elapsedMs}ms`);
      const claimedBody = (await claimRes.json()) as { job: ProvisionJobRecord };
      assert.equal(claimedBody.job.job_id, cleanupJob.job_id);
      assert.equal(claimedBody.job.lane, "cleanup");
      assert.equal(claimedBody.job.claimed_by, "prov-eos");
      // build_up remains queued
      assert.equal(store.getProvisionJob(buildJob.job_id)?.status, "queued");

      // 3. Heartbeat rejects wrong claimed_by with 409 and appends build logs for matching claimed_by
      const badHb = await fetch(`${base}/api/provisioner/jobs/${cleanupJob.job_id}/heartbeat`, {
        method: "POST",
        headers: provHeaders,
        body: JSON.stringify({ claimed_by: "impostor-node", lease_ttl_s: 60 }),
      });
      assert.equal(badHb.status, 409);

      const goodHb = await fetch(`${base}/api/provisioner/jobs/${cleanupJob.job_id}/heartbeat`, {
        method: "POST",
        headers: provHeaders,
        body: JSON.stringify({
          claimed_by: "prov-eos",
          lease_ttl_s: 120,
          log_lines: ["[SLOT-1] Stopping ephemeral session...", "[SLOT-1] Session purged cleanly."],
        }),
      });
      assert.equal(goodHb.status, 200);
      const buildLogs = store.listAttemptLogs(attemptId).filter((l) => l.stream === "build");
      assert.equal(buildLogs.length, 2);
      assert.equal(buildLogs[0]?.stream, "build");
      assert.equal(buildLogs[0]?.line, "[SLOT-1] Stopping ephemeral session...");
      assert.equal(buildLogs[1]?.line, "[SLOT-1] Session purged cleanly.");

      // 4. Complete job persists result and terminal status
      const completeRes = await fetch(`${base}/api/provisioner/jobs/${cleanupJob.job_id}/complete`, {
        method: "POST",
        headers: provHeaders,
        body: JSON.stringify({
          claimed_by: "prov-eos",
          status: "completed",
          result: { cleaned: true, slot_state: "warm_idle" },
        }),
      });
      assert.equal(completeRes.status, 200);
      const finishedJob = store.getProvisionJob(cleanupJob.job_id);
      assert.equal(finishedJob?.status, "completed");
      assert.deepEqual(finishedJob?.result, { cleaned: true, slot_state: "warm_idle" });
      assert.ok(finishedJob?.finished_at);
    } finally {
      server.closeAllConnections();
      await new Promise<void>((resolve) => server.close(() => resolve()));
      store.close();
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("persists and filters provision_slots via POST /api/provisioner/slots/sync and GET /api/provisioner/slots", async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-prov-slots-"));
    const dbPath = path.join(dir, "hub.sqlite");
    const artifactsDir = path.join(dir, "artifacts");
    let store = new TestLabStore({ dbPath, artifactsDir });
    let server = createPortalServer({ store, provisionerToken: "prov-tok" });
    await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
    let base = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;

    try {
      // Unauthorized sync must return 401
      const unauthRes = await fetch(`${base}/api/provisioner/slots/sync`, {
        method: "POST",
        headers: { "Content-Type": "application/json", Authorization: "Bearer wrong-tok" },
        body: JSON.stringify({ slots: [] }),
      });
      assert.equal(unauthRes.status, 401);

      const now = new Date().toISOString();
      const syncRes = await fetch(`${base}/api/provisioner/slots/sync`, {
        method: "POST",
        headers: { "Content-Type": "application/json", Authorization: "Bearer prov-tok" },
        body: JSON.stringify({
          slots: [
            {
              node_id: "eos",
              slot_id: "valid-slot-1",
              compose_project: "fullmag-worktree-valid-slot-1",
              state: "leased",
              current_commit_sha: "a".repeat(40),
              frontend_ready: true,
              leased_attempt_id: "att_1",
              leased_recorder_session_id: null,
              free_disk_bytes: 80 * 1024 * 1024 * 1024,
              block_reason: null,
              updated_at: now,
            },
            {
              node_id: "eos",
              slot_id: "valid-slot-2",
              compose_project: "fullmag-worktree-valid-slot-2",
              state: "warm_idle",
              current_commit_sha: "b".repeat(40),
              frontend_ready: false,
              leased_attempt_id: null,
              leased_recorder_session_id: null,
              free_disk_bytes: 80 * 1024 * 1024 * 1024,
              block_reason: null,
              updated_at: now,
            },
            {
              node_id: "ares",
              slot_id: "valid-slot-1",
              compose_project: "fullmag-worktree-valid-slot-1",
              state: "empty",
              current_commit_sha: null,
              frontend_ready: false,
              leased_attempt_id: null,
              leased_recorder_session_id: null,
              free_disk_bytes: 120 * 1024 * 1024 * 1024,
              block_reason: null,
              updated_at: now,
            },
          ] satisfies ProvisionSlotRecord[],
        }),
      });
      assert.equal(syncRes.status, 200);

      // Restart store + server to verify SQLite durability
      server.closeAllConnections();
      await new Promise<void>((resolve) => server.close(() => resolve()));
      store.close();
      store = new TestLabStore({ dbPath, artifactsDir });
      server = createPortalServer({ store, provisionerToken: "prov-tok" });
      await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
      base = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;

      const eosRes = await fetch(`${base}/api/provisioner/slots?node_id=eos`, {
        headers: { Authorization: "Bearer prov-tok" },
      });
      assert.equal(eosRes.status, 200);
      const eosBody = (await eosRes.json()) as { slots: ProvisionSlotRecord[] };
      assert.equal(eosBody.slots.length, 2);
      assert.equal(eosBody.slots[0]?.slot_id, "valid-slot-1");
      assert.equal(eosBody.slots[0]?.frontend_ready, true);
      assert.equal(eosBody.slots[1]?.slot_id, "valid-slot-2");
      assert.equal(eosBody.slots[1]?.frontend_ready, false);

      const allRes = await fetch(`${base}/api/provisioner/slots`, {
        headers: { Authorization: "Bearer prov-tok" },
      });
      assert.equal(allRes.status, 200);
      const allBody = (await allRes.json()) as { slots: ProvisionSlotRecord[] };
      assert.equal(allBody.slots.length, 3);
    } finally {
      server.closeAllConnections();
      await new Promise<void>((resolve) => server.close(() => resolve()));
      store.close();
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("routes automatic Git comparisons only to a provisioner that supports fast RPC", async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-rpc-selection-"));
    const store = new TestLabStore({ dbPath: ":memory:", artifactsDir: dir });
    try {
      const compare = () => portalApi.dispatchFastRpcToProvisioner(store, {
        rpcKind: "git_diff_files", payload: { base_sha: "a".repeat(40), head_sha: "b".repeat(40) }, timeoutMs: 200,
      });
      store.upsertRunnerNode({ node_id: "legacy", capabilities: ["fullmag-checkout-provision"] });
      await assert.rejects(compare, (err: unknown) => (err as { code?: string }).code === "PROVISIONER_OFFLINE");
      store.upsertRunnerNode({ node_id: "v4", capabilities: ["fast-rpc"] });
      store.upsertRunnerNode({ node_id: "legacy", capabilities: ["fullmag-checkout-provision"] });
      const result = compare();
      const job = store.claimNextProvisionJob({ node_id: "v4", lanes: ["fast_rpc"], claimed_by: "v4" });
      if (job) {
        store.completeProvisionJob({
          job_id: job.job_id, claimed_by: "v4", status: "completed", result: { changed_files: ["testlab/package.json"] },
        });
      }
      assert.deepEqual((await result).changed_files, ["testlab/package.json"]);
    } finally {
      store.close();
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("dispatches fast_rpc (translate_mx3 & git_diff_files) via dispatchFastRpcToProvisioner and enforces timeout", async () => {
    assert.equal(typeof portalApi.dispatchFastRpcToProvisioner, "function");
    const dispatchFastRpcToProvisioner = portalApi.dispatchFastRpcToProvisioner;

    const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-fast-rpc-"));
    const store = new TestLabStore({
      dbPath: path.join(dir, "hub.sqlite"),
      artifactsDir: path.join(dir, "artifacts"),
    });
    const server = createPortalServer({ store, provisionerToken: "prov-tok" });
    await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
    const base = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
    const provHeaders = {
      "Content-Type": "application/json",
      Authorization: "Bearer prov-tok",
    };

    try {
      const files = Array.from({ length: 420 }, (_, i) => `crates/fullmag-fdm/src/field_${i}.rs`);
      // Simulate outbound-pull provisioner claiming fast_rpc via long-poll
      const workerLoop = (async () => {
        for (let i = 0; i < 2; i += 1) {
          const claimRes = await fetch(`${base}/api/provisioner/claim`, {
            method: "POST",
            headers: provHeaders,
            body: JSON.stringify({
              node_id: "eos",
              claimed_by: "prov-eos",
              lanes: ["fast_rpc"],
              wait_ms: 5000,
            }),
          });
          assert.equal(claimRes.status, 200);
          const { job } = (await claimRes.json()) as { job: ProvisionJobRecord };
          assert.equal(job.lane, "fast_rpc");
          assert.equal(job.priority, 200);
          const rpcKind = job.payload.rpc_kind;
          const result =
            rpcKind === "translate_mx3"
              ? {
                  canonical_python_script: "import fullmag as fm\n",
                  translator_source: "fullmag_importer",
                }
              : {
                  changed_files: files,
                  files,
                };
          const compRes = await fetch(`${base}/api/provisioner/jobs/${job.job_id}/complete`, {
            method: "POST",
            headers: provHeaders,
            body: JSON.stringify({
              claimed_by: "prov-eos",
              status: "completed",
              result,
            }),
          });
          assert.equal(compRes.status, 200);
        }
      })();

      const mx3Out = await dispatchFastRpcToProvisioner(store, {
        nodeId: "eos",
        rpcKind: "translate_mx3",
        payload: { mx3_source: "SetGridSize(16, 16, 1)" },
        timeoutMs: 3000,
      });
      assert.equal(mx3Out.translator_source, "fullmag_importer");

      const diffOut = await dispatchFastRpcToProvisioner(store, {
        nodeId: "eos",
        rpcKind: "git_diff_files",
        payload: { base_sha: "a".repeat(40), head_sha: "b".repeat(40) },
        timeoutMs: 3000,
      });
      assert.deepEqual(diffOut.changed_files, files);
      assert.deepEqual(diffOut.files, files);

      await workerLoop;

      // Unclaimed fast_rpc must reject cleanly on timeoutMs and cancel the queued job
      await assert.rejects(
        () =>
          dispatchFastRpcToProvisioner(store, {
            nodeId: "offline-node",
            rpcKind: "git_diff_files",
            payload: { base_sha: "a".repeat(40), head_sha: "b".repeat(40) },
            timeoutMs: 60,
          }),
        /FAST_RPC_TIMEOUT|Przekroczono limit czasu/i,
      );
      assert.equal(
        store.claimNextProvisionJob({
          node_id: "offline-node",
          lanes: ["fast_rpc"],
          claimed_by: "late-prov",
        }),
        null,
      );
    } finally {
      server.closeAllConnections();
      await new Promise<void>((resolve) => server.close(() => resolve()));
      store.close();
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("preserves worker /api/workers/attempts/:id/provision* compatibility and server-owned exec_solver/cleanup bindings across Hub restart", async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-prov-worker-"));
    const dbPath = path.join(dir, "hub.sqlite");
    const artifactsDir = path.join(dir, "artifacts");
    let store = new TestLabStore({ dbPath, artifactsDir });
    const workerCreds = [
      {
        token: "worker-tok",
        worker_id: "runner-solver-1",
        worker_type: "runner-solver" as const,
        allowed_environment_ids: ["env-fullmag-solver"],
      },
    ];
    let server = createPortalServer({
      store,
      provisionerToken: "prov-tok",
      workerCredentials: workerCreds,
    });
    await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
    let base = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
    const workerHeaders = {
      "Content-Type": "application/json",
      Authorization: "Bearer worker-tok",
    };
    const provHeaders = {
      "Content-Type": "application/json",
      Authorization: "Bearer prov-tok",
    };

    try {
      const hbNode = await fetch(`${base}/api/provisioner/heartbeat`, {
        method: "POST",
        headers: provHeaders,
        body: JSON.stringify({
          node_id: "eos",
          hostname: "eos",
          capabilities: ["fullmag-checkout-provision"],
          checkouts: [],
        }),
      });
      assert.equal(hbNode.status, 200);

      store.createScenarioDraft({
        scenario_id: "worker-prov-restart",
        title: "Worker Provision Restart Test",
        goal: "Verify worker provision job and server-owned container record survive Hub restart.",
        mode: "solver_headless",
        timeout_s: 43_200,
        target: "fullmag-solver",
        profile: "fullmag-fdm-cpu",
        entrypoint_source: "print('hello')\n",
        steps: [{ step_id: "s1", action: "Run" }],
        assertions: [
          { assertion_id: "a1", step_id: "s1", kind: "solver.completed" },
          {
            assertion_id: "a2",
            step_id: "s1",
            kind: "numeric.close",
            actual: { artifact: "observables.json", field: "mx" },
            reference: { field: "mx" },
            expected_value: 0,
            atol: 1e-3,
            rtol: 0,
            unit: "1",
          },
        ],
      });
      store.enqueueRun({
        scenario_id: "worker-prov-restart",
        environment_id: "env-fullmag-solver",
        requested_node_id: "eos",
      });
      const claimAttempt = store.claimNextAttempt({
        worker_id: "runner-solver-1",
        worker_type: "runner-solver",
        supported_modes: ["solver_headless"],
        environment_ids: ["env-fullmag-solver"],
        node_id: "eos",
      });
      assert.ok(claimAttempt);
      store.heartbeatAttempt(claimAttempt.attempt_id, {
        worker_id: "runner-solver-1",
        lease_token: claimAttempt.lease_token,
        lease_generation: claimAttempt.lease_generation,
        status: "running",
      });
      store.updateAttemptStage(claimAttempt.attempt_id, {
        worker_id: "runner-solver-1",
        lease_token: claimAttempt.lease_token,
        lease_generation: claimAttempt.lease_generation,
        stage_key: "checkout_build",
        status: "running",
        summary: "Building",
      });

      // Worker requests reuse_or_build
      const reqBuildRes = await fetch(`${base}/api/workers/attempts/${claimAttempt.attempt_id}/provision`, {
        method: "POST",
        headers: workerHeaders,
        body: JSON.stringify({
          worker_id: "runner-solver-1",
          node_id: "eos",
          checkout_id: "master",
          target_commit: "a".repeat(40),
          needs_frontend: false,
          mode: "reuse_or_build",
        }),
      });
      assert.equal(reqBuildRes.status, 202);
      const { job: createdJob } = (await reqBuildRes.json()) as { job: { job_id: string; status: string } };
      assert.equal(createdJob.status, "pending");

      // Provisioner claims and completes reuse_or_build
      const provClaim1 = await fetch(`${base}/api/provisioner/claim`, {
        method: "POST",
        headers: provHeaders,
        body: JSON.stringify({ node_id: "eos", claimed_by: "prov-eos" }),
      });
      assert.equal(provClaim1.status, 200);
      const { job: claimedBuild } = (await provClaim1.json()) as { job: { job_id: string; mode?: string } };
      assert.equal(claimedBuild.job_id, createdJob.job_id);
      assert.equal(claimedBuild.mode, "reuse_or_build");

      const provComp1 = await fetch(`${base}/api/provisioner/jobs/${createdJob.job_id}/complete`, {
        method: "POST",
        headers: provHeaders,
        body: JSON.stringify({
          status: "ready",
          result: {
            checkout_id: "master",
            commit_sha: "a".repeat(40),
            compose_project: "fullmag-worktree-valid-slot-1",
            target_url: "http://127.0.0.1:18081",
            backend_api_url: "http://127.0.0.1:18081",
            backend_container: "fullmag-worktree-valid-slot-1-backend-1",
            ephemeral_dir: "/tmp/testlab-ephemeral-restart-1",
            attached_network: "fullmag-worktree-valid-slot-1_default",
            attached_container: "runner-solver-1",
          },
        }),
      });
      assert.equal(provComp1.status, 200);

      // Restart Hub server + SQLite store mid-attempt!
      server.closeAllConnections();
      await new Promise<void>((resolve) => server.close(() => resolve()));
      store.close();
      store = new TestLabStore({ dbPath, artifactsDir });
      server = createPortalServer({
        store,
        provisionerToken: "prov-tok",
        workerCredentials: workerCreds,
      });
      await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
      base = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;

      // Worker polls build job after Hub restart -> still gets status: "ready" + result!
      const pollBuildRes = await fetch(
        `${base}/api/workers/attempts/${claimAttempt.attempt_id}/provision/${createdJob.job_id}`,
        { headers: workerHeaders },
      );
      assert.equal(pollBuildRes.status, 200);
      const polledBuild = (await pollBuildRes.json()) as {
        job: { status: string; result: Record<string, unknown> | null };
      };
      assert.equal(polledBuild.job.status, "ready");
      assert.equal(polledBuild.job.result?.backend_container, "fullmag-worktree-valid-slot-1-backend-1");

      // Exercise the real worker-to-provisioner handoff for a twelve-hour scenario.
      assert.equal(claimAttempt.timeout_s, 43_200);
      const execRes = await fetch(`${base}/api/workers/attempts/${claimAttempt.attempt_id}/provision`, {
        method: "POST",
        headers: workerHeaders,
        body: JSON.stringify({
          worker_id: "runner-solver-1",
          node_id: "eos",
          checkout_id: "master",
          mode: "exec_solver",
          exec_payload: {
            script_rel_path: "scenario.py",
            files: [{ path: "package/scenario.py", content_base64: Buffer.from("print('hello')").toString("base64") }],
            timeout_s: claimAttempt.timeout_s,
          },
        }),
      });
      assert.equal(execRes.status, 202);
      const execClaim = await fetch(`${base}/api/provisioner/claim`, {
        method: "POST",
        headers: provHeaders,
        body: JSON.stringify({ node_id: "eos", claimed_by: "prov-eos", lanes: ["build_up"] }),
      });
      assert.equal(execClaim.status, 200);
      const { job: execJob } = (await execClaim.json()) as {
        job: { job_id: string; mode: string; backend_container: string; exec_payload: { timeout_s: number } };
      };
      assert.equal(execJob.mode, "exec_solver");
      assert.equal(execJob.backend_container, polledBuild.job.result?.backend_container);
      assert.equal(execJob.exec_payload.timeout_s, claimAttempt.timeout_s);
      store.completeProvisionJob({
        job_id: execJob.job_id, claimed_by: "prov-eos", status: "completed", result: { exit_code: 0 },
      });

      // Worker requests cleanup after Hub restart -> server derives server-owned container/network from SQLite!
      const reqCleanupRes = await fetch(`${base}/api/workers/attempts/${claimAttempt.attempt_id}/provision`, {
        method: "POST",
        headers: workerHeaders,
        body: JSON.stringify({
          worker_id: "runner-solver-1",
          node_id: "eos",
          checkout_id: "master",
          mode: "cleanup",
        }),
      });
      assert.equal(reqCleanupRes.status, 202);
      const { job: cleanupCreated } = (await reqCleanupRes.json()) as {
        job: { job_id: string; status: string };
      };
      assert.equal(cleanupCreated.status, "pending");

      const provClaim2 = await fetch(`${base}/api/provisioner/claim`, {
        method: "POST",
        headers: provHeaders,
        body: JSON.stringify({ node_id: "eos", claimed_by: "prov-eos", lanes: ["cleanup"] }),
      });
      assert.equal(provClaim2.status, 200);
      const { job: claimedCleanup } = (await provClaim2.json()) as {
        job: {
          job_id: string;
          lane: string;
          backend_container?: string;
          ephemeral_dir?: string;
          attached_network?: string;
        };
      };
      assert.equal(claimedCleanup.job_id, cleanupCreated.job_id);
      assert.equal(claimedCleanup.lane, "cleanup");
      assert.equal(claimedCleanup.backend_container, "fullmag-worktree-valid-slot-1-backend-1");
      assert.equal(claimedCleanup.ephemeral_dir, "/tmp/testlab-ephemeral-restart-1");
      assert.equal(claimedCleanup.attached_network, "fullmag-worktree-valid-slot-1_default");
    } finally {
      server.closeAllConnections();
      await new Promise<void>((resolve) => server.close(() => resolve()));
      store.close();
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("propagates repo_suite_image and repo_suite_env from catalogEntries for fullmag-py-dsl-unit", async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-prov-reposuite-"));
    const store = new TestLabStore({
      dbPath: path.join(dir, "hub.sqlite"),
      artifactsDir: path.join(dir, "artifacts"),
    });
    const catalogEntry = {
      scenario_id: "fullmag-py-dsl-unit",
      title: "Fullmag Python DSL & ProblemIR Unit Suite",
      goal: "Verify Python DSL unit tests",
      mode: "solver_headless" as const,
      target: "fullmag-repo-unit",
      profile: "repo-unit-isolated",
      catalog_tier: "pr_gate" as const,
      execution_adapter: "repo_command" as const,
      repo_suite_key: "fullmag-py-dsl-unit",
      docker_image: "auto:fullmag-dev-backend",
      env: {
        PYTHONPATH: "/workspace/packages/fullmag-py/src",
        PYTHONDONTWRITEBYTECODE: "1",
      },
      command: ["python3", "-B", "-m", "unittest", "discover", "-s", "packages/fullmag-py/tests", "-p", "test_api.py", "-v"],
      steps: [{ step_id: "run", action: "run" }],
      assertions: [{ assertion_id: "suite_ok", step_id: "run", kind: "solver.completed" as const }],
    };
    store.syncDeclarativeCatalog([catalogEntry]);
    store.upsertRunnerNode({
      node_id: "eos",
      hostname: "eos.lan",
      display_name: "EOS",
      main_repo: "/repo/fullmag",
      checkouts: [],
      capabilities: ["docker"],
      gpu_available: false,
      gpu_devices: [],
    });

    const workerCreds = [
      {
        token: "worker-tok",
        worker_id: "runner-solver-1",
        worker_type: "runner-solver" as const,
        allowed_environment_ids: ["env-fullmag-repo-unit"],
      },
    ];
    const server = createPortalServer({
      store,
      provisionerToken: "prov-tok",
      workerCredentials: workerCreds,
      catalogEntries: [catalogEntry],
    });
    await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
    const base = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
    const workerHeaders = { "Content-Type": "application/json", Authorization: "Bearer worker-tok" };
    const provHeaders = { "Content-Type": "application/json", Authorization: "Bearer prov-tok" };

    try {
      const hbNode = await fetch(`${base}/api/provisioner/heartbeat`, {
        method: "POST",
        headers: provHeaders,
        body: JSON.stringify({
          node_id: "eos",
          hostname: "eos",
          capabilities: ["fullmag-checkout-provision"],
          checkouts: [],
        }),
      });
      assert.equal(hbNode.status, 200);

      const { run } = store.enqueueRun({
        scenario_id: "fullmag-py-dsl-unit",
        environment_id: "env-fullmag-repo-unit",
        requested_node_id: "eos",
      });
      const claimAttemptRes = await fetch(`${base}/api/workers/claim`, {
        method: "POST",
        headers: workerHeaders,
        body: JSON.stringify({
          worker_id: "runner-solver-1",
          worker_type: "runner-solver",
          supported_modes: ["solver_headless"],
          environment_ids: ["env-fullmag-repo-unit"],
          node_id: "eos",
        }),
      });
      assert.equal(claimAttemptRes.status, 200);
      const { assignment } = (await claimAttemptRes.json()) as {
        assignment: { attempt_id: string; lease_token: string; lease_generation: number };
      };
      assert.equal(run.attempts[0]?.attempt_id, assignment.attempt_id);
      store.heartbeatAttempt(assignment.attempt_id, {
        worker_id: "runner-solver-1",
        lease_token: assignment.lease_token,
        lease_generation: assignment.lease_generation,
        status: "running",
      });

      const provReq = await fetch(`${base}/api/workers/attempts/${assignment.attempt_id}/provision`, {
        method: "POST",
        headers: workerHeaders,
        body: JSON.stringify({
          worker_id: "runner-solver-1",
          node_id: "eos",
          checkout_id: "master",
          mode: "repo_suite",
          repo_suite_key: "fullmag-py-dsl-unit",
        }),
      });
      assert.equal(provReq.status, 202);

      const provClaim = await fetch(`${base}/api/provisioner/claim`, {
        method: "POST",
        headers: provHeaders,
        body: JSON.stringify({ node_id: "eos", claimed_by: "prov-eos", lanes: ["build_up"] }),
      });
      assert.equal(provClaim.status, 200);
      const { job } = (await provClaim.json()) as {
        job: {
          mode: string;
          repo_suite_key: string;
          repo_suite_image: string;
          repo_suite_env: Record<string, string>;
          repo_suite_command: string[];
        };
      };
      assert.equal(job.mode, "repo_suite");
      assert.equal(job.repo_suite_key, "fullmag-py-dsl-unit");
      assert.equal(job.repo_suite_image, "auto:fullmag-dev-backend");
      assert.deepEqual(job.repo_suite_env, {
        PYTHONPATH: "/workspace/packages/fullmag-py/src",
        PYTHONDONTWRITEBYTECODE: "1",
      });
      assert.ok(job.repo_suite_command.includes("test_api.py"));
    } finally {
      server.closeAllConnections();
      await new Promise<void>((resolve) => server.close(() => resolve()));
      store.close();
      rmSync(dir, { recursive: true, force: true });
    }
  });
});

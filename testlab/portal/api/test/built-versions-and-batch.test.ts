import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import type { AddressInfo } from "node:net";
import os from "node:os";
import path from "node:path";
import { describe, it } from "node:test";

import type {
  BatchRunResponse,
  NodeBuildInventorySnapshot,
  PortalStreamMessage,
  ProvisionerBuildsResponse,
  ProvisionSlotRecord,
} from "@testlab/contracts";
import { TestLabStore } from "@testlab/orchestration";
import { createPortalServer } from "../dist/index.js";

function sampleInventory(nodeId = "eos"): NodeBuildInventorySnapshot {
  const now = new Date().toISOString();
  return {
    node_id: nodeId,
    active_cuda_architectures: "75-real;86-real",
    max_built_versions: 3,
    max_built_bytes: 24 * 1024 ** 3,
    free_disk_bytes: 880 * 1024 ** 3,
    disk_used_pct: 7,
    packages: [
      {
        node_id: nodeId,
        package_key: "1".repeat(64),
        commit_sha: "a".repeat(40),
        commit_date: now,
        commit_title: "feat: built clean package",
        runtime_source_digest: "2".repeat(64),
        source_dirty: false,
        build_mode: "cuda-fem-gpu",
        cuda_architectures: "75-real;86-real",
        compatible_with_node: true,
        size_bytes: 6_100_000_000,
        built_at: now,
      },
      {
        node_id: nodeId,
        package_key: "3".repeat(64),
        commit_sha: "b".repeat(40),
        commit_date: now,
        commit_title: "wip: dirty dev build",
        runtime_source_digest: "4".repeat(64),
        source_dirty: true,
        build_mode: "cuda-fem-gpu",
        cuda_architectures: "75-real;86-real",
        compatible_with_node: true, // Store must force false when source_dirty is true
        size_bytes: 6_050_000_000,
        built_at: new Date(Date.now() - 60_000).toISOString(),
      },
    ],
    shared_volumes: [
      { role: "packages", volume_name: "fullmag-shared-packages-v1-abc", present: true, retained_entries: 2, max_entries: 3 },
      { role: "cargo", volume_name: "fullmag-shared-cargo-v1-abc", present: true },
      { role: "pnpm", volume_name: "fullmag-shared-pnpm-v1-abc", present: true },
    ],
    last_cleanup: {
      ran_at: now,
      trigger: "post_build",
      status: "succeeded",
      max_built_versions: 3,
      kept_built_versions: 2,
      evicted_package_keys: ["9".repeat(64)],
      removed_dev_tags: ["fullmag/development-backend:inputs-old1"],
      removed_slot_images: ["fullmag/fullmag-worktree-valid-slot-4-0123456789abcdef-base:sha-1"],
      buildkit_summary: "Total: 1.2GB",
      free_disk_bytes_before: 870 * 1024 ** 3,
      free_disk_bytes_after: 880 * 1024 ** 3,
      errors: [],
    },
    updated_at: now,
  };
}

describe("Built versions inventory, admin cleanup/evict, and batch runs API", () => {
  it("persists node build inventory across restarts, forces dirty packages incompatible, and emits SSE events", async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-builds-sync-"));
    const dbPath = path.join(dir, "hub.sqlite");
    const artifactsDir = path.join(dir, "artifacts");
    let store = new TestLabStore({ dbPath, artifactsDir });
    let server = createPortalServer({ store, provisionerToken: "prov-secret" });
    await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
    let base = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;

    const seenEvents: PortalStreamMessage[] = [];
    const unsub = store.subscribe((msg) => {
      if (msg.type === "provisioner.builds_updated" || msg.type === "provisioner.slots_updated") {
        seenEvents.push(msg);
      }
    });

    try {
      // 401 without provisioner token
      const unauth = await fetch(`${base}/api/provisioner/builds/sync`, {
        method: "POST",
        headers: { "Content-Type": "application/json", Authorization: "Bearer wrong" },
        body: JSON.stringify(sampleInventory("eos")),
      });
      assert.equal(unauth.status, 401);

      // Sync builds
      const syncRes = await fetch(`${base}/api/provisioner/builds/sync`, {
        method: "POST",
        headers: { "Content-Type": "application/json", Authorization: "Bearer prov-secret" },
        body: JSON.stringify(sampleInventory("eos")),
      });
      assert.equal(syncRes.status, 200);

      // Sync slots batch (2 slots on eos -> exactly 1 provisioner.slots_updated SSE event)
      const now = new Date().toISOString();
      const slotsRes = await fetch(`${base}/api/provisioner/slots/sync`, {
        method: "POST",
        headers: { "Content-Type": "application/json", Authorization: "Bearer prov-secret" },
        body: JSON.stringify({
          slots: [
            {
              node_id: "eos",
              slot_id: "valid-slot-1",
              compose_project: "fullmag-worktree-valid-slot-1-0123456789abcdef",
              state: "warm_idle",
              current_commit_sha: "a".repeat(40),
              frontend_ready: true,
              leased_attempt_id: null,
              leased_recorder_session_id: null,
              free_disk_bytes: 880 * 1024 ** 3,
              block_reason: null,
              updated_at: now,
            },
            {
              node_id: "eos",
              slot_id: "valid-slot-2",
              compose_project: "fullmag-worktree-valid-slot-2-0123456789abcdef",
              state: "empty",
              current_commit_sha: null,
              frontend_ready: false,
              leased_attempt_id: null,
              leased_recorder_session_id: null,
              free_disk_bytes: 880 * 1024 ** 3,
              block_reason: null,
              updated_at: now,
            },
          ] satisfies ProvisionSlotRecord[],
        }),
      });
      assert.equal(slotsRes.status, 200);
      assert.equal(seenEvents.filter((e) => e.type === "provisioner.builds_updated").length, 1);
      assert.equal(seenEvents.filter((e) => e.type === "provisioner.slots_updated").length, 1);

      // Invalid slots[1] must roll back entire slots/sync batch and emit zero extra SSE events
      const beforeRollbackEvents = seenEvents.filter((e) => e.type === "provisioner.slots_updated").length;
      const badSlotsRes = await fetch(`${base}/api/provisioner/slots/sync`, {
        method: "POST",
        headers: { "Content-Type": "application/json", Authorization: "Bearer prov-secret" },
        body: JSON.stringify({
          slots: [
            {
              node_id: "eos",
              slot_id: "valid-slot-3",
              compose_project: "fullmag-worktree-valid-slot-3-0123456789abcdef",
              state: "empty",
              current_commit_sha: null,
              frontend_ready: false,
              leased_attempt_id: null,
              leased_recorder_session_id: null,
              free_disk_bytes: 880 * 1024 ** 3,
              block_reason: null,
              updated_at: now,
            },
            {
              node_id: "eos",
              slot_id: "valid-slot-4",
              compose_project: "fullmag-worktree-valid-slot-4-0123456789abcdef",
              state: "totally_invalid_state",
              updated_at: now,
            },
          ],
        }),
      });
      assert.equal(badSlotsRes.status, 400);
      assert.equal(store.listProvisionSlots("eos").some((s) => s.slot_id === "valid-slot-3"), false);
      assert.equal(
        seenEvents.filter((e) => e.type === "provisioner.slots_updated").length,
        beforeRollbackEvents,
      );

      // Restart to prove SQLite durability (migration 017)
      unsub();
      server.closeAllConnections();
      await new Promise<void>((resolve) => server.close(() => resolve()));
      store.close();

      store = new TestLabStore({ dbPath, artifactsDir });
      server = createPortalServer({ store, provisionerToken: "prov-secret" });
      await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
      base = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;

      const getRes = await fetch(`${base}/api/provisioner/builds?node_id=eos`, {
        headers: { Authorization: "Bearer prov-secret" },
      });
      assert.equal(getRes.status, 200);
      const body = (await getRes.json()) as ProvisionerBuildsResponse;
      assert.equal(body.max_built_versions_default, 3);
      assert.equal(body.slots.length, 2);
      assert.equal(body.inventories.length, 1);
      const inv = body.inventories[0]!;
      assert.equal(inv.node_id, "eos");
      assert.equal(inv.packages.length, 2);
      const cleanPkg = inv.packages.find((p) => p.commit_sha === "a".repeat(40));
      const dirtyPkg = inv.packages.find((p) => p.commit_sha === "b".repeat(40));
      assert.equal(cleanPkg?.compatible_with_node, true);
      assert.equal(dirtyPkg?.source_dirty, true);
      assert.equal(dirtyPkg?.compatible_with_node, false);
      assert.equal(inv.last_cleanup?.kept_built_versions, 2);
    } finally {
      server.closeAllConnections();
      await new Promise<void>((resolve) => server.close(() => resolve()));
      store.close();
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("enforces admin session on evict/cleanup, rejects leased slot eviction, and never spawns reconcile on expired admin cleanup leases", async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-builds-admin-"));
    const store = new TestLabStore({ dbPath: ":memory:", artifactsDir: dir });
    const server = createPortalServer({
      store,
      provisionerToken: "prov-secret",
      authMode: "github_oauth",
      publicOrigin: "http://127.0.0.1:4180",
      githubOAuth: {
        clientId: "cid",
        clientSecret: "csec",
        repo: "MateuszZelent/fullmag",
        allowedUsers: ["admin-user", "member-user"],
        adminUsers: ["admin-user"],
        sessionSecret: "0123456789abcdef0123456789abcdef",
        sessionTtlSeconds: 3600,
      },
    });
    await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
    const base = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;

    try {
      store.upsertRunnerNode({
        node_id: "eos",
        hostname: "eos",
        display_name: "eos",
        main_repo: "/repo",
        checkouts: [],
        capabilities: ["slot-pool-v4"],
        gpu_available: true,
        gpu_label: "RTX 3080",
      });
      const now = new Date().toISOString();
      store.upsertProvisionSlot({
        node_id: "eos",
        slot_id: "valid-slot-1",
        compose_project: "fullmag-worktree-valid-slot-1-0123456789abcdef",
        state: "warm_idle",
        current_commit_sha: "a".repeat(40),
        frontend_ready: true,
        leased_attempt_id: null,
        leased_recorder_session_id: null,
        free_disk_bytes: 800 * 1024 ** 3,
        block_reason: null,
        updated_at: now,
      });
      store.upsertProvisionSlot({
        node_id: "eos",
        slot_id: "valid-slot-2",
        compose_project: "fullmag-worktree-valid-slot-2-0123456789abcdef",
        state: "leased",
        current_commit_sha: "b".repeat(40),
        frontend_ready: false,
        leased_attempt_id: "att_live",
        leased_recorder_session_id: null,
        free_disk_bytes: 800 * 1024 ** 3,
        block_reason: null,
        updated_at: now,
      });

      // Machine API token and provisioner token must be rejected from admin cleanup/evict routes
      const adminUser = store.upsertGitHubUser({
        github_id: 1,
        github_login: "admin-user",
        display_name: "Admin",
        avatar_url: null,
        role: "admin",
        is_bootstrap_admin: true,
      });
      const memberUser = store.upsertGitHubUser({
        github_id: 2,
        github_login: "member-user",
        display_name: "Member",
        avatar_url: null,
        role: "member",
      });
      const { rawToken: apiTok } = store.createApiToken({
        owner_user_id: adminUser.user_id,
        label: "ci-op",
        scopes: ["operator"],
      });
      const { rawToken: adminCookie } = store.createUserSession(adminUser.user_id, 3600);
      const { rawToken: memberCookie } = store.createUserSession(memberUser.user_id, 3600);

      const unauthCleanup = await fetch(`${base}/api/provisioner/builds/cleanup`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ node_id: "eos" }),
      });
      assert.equal(unauthCleanup.status, 401);

      const provTokCleanup = await fetch(`${base}/api/provisioner/builds/cleanup`, {
        method: "POST",
        headers: { "Content-Type": "application/json", Authorization: "Bearer prov-secret" },
        body: JSON.stringify({ node_id: "eos" }),
      });
      assert.equal(provTokCleanup.status, 401);

      const apiTokCleanup = await fetch(`${base}/api/provisioner/builds/cleanup`, {
        method: "POST",
        headers: { "Content-Type": "application/json", Authorization: `Bearer ${apiTok}` },
        body: JSON.stringify({ node_id: "eos" }),
      });
      assert.equal(apiTokCleanup.status, 403);

      const memberEvict = await fetch(`${base}/api/provisioner/slots/valid-slot-1/evict`, {
        method: "POST",
        headers: { "Content-Type": "application/json", Cookie: `fmv_session=${memberCookie}` },
        body: JSON.stringify({ node_id: "eos" }),
      });
      assert.equal(memberEvict.status, 403);

      // Unknown node_id must be rejected with 404 (never enqueue orphaned job)
      const unknownNodeEvict = await fetch(`${base}/api/provisioner/slots/valid-slot-1/evict`, {
        method: "POST",
        headers: { "Content-Type": "application/json", Cookie: `fmv_session=${adminCookie}` },
        body: JSON.stringify({ node_id: "nonexistent-node" }),
      });
      assert.equal(unknownNodeEvict.status, 404);

      // Leased slot eviction must fail with 409 Conflict
      const leasedEvict = await fetch(`${base}/api/provisioner/slots/valid-slot-2/evict`, {
        method: "POST",
        headers: { "Content-Type": "application/json", Cookie: `fmv_session=${adminCookie}` },
        body: JSON.stringify({ node_id: "eos" }),
      });
      assert.equal(leasedEvict.status, 409);

      // Admin session can enqueue warm_idle evict & cleanup_build_cache; duplicate requests deduplicate
      const okEvict = await fetch(`${base}/api/provisioner/slots/valid-slot-1/evict`, {
        method: "POST",
        headers: { "Content-Type": "application/json", Cookie: `fmv_session=${adminCookie}` },
        body: JSON.stringify({ node_id: "eos" }),
      });
      assert.equal(okEvict.status, 202);
      const okEvictBody = (await okEvict.json()) as { job: { job_id: string } };
      const dupEvict = await fetch(`${base}/api/provisioner/slots/valid-slot-1/evict`, {
        method: "POST",
        headers: { "Content-Type": "application/json", Cookie: `fmv_session=${adminCookie}` },
        body: JSON.stringify({ node_id: "eos" }),
      });
      assert.equal(dupEvict.status, 202);
      const dupEvictBody = (await dupEvict.json()) as { deduplicated?: boolean; job: { job_id: string } };
      assert.equal(dupEvictBody.deduplicated, true);
      assert.equal(dupEvictBody.job.job_id, okEvictBody.job.job_id);

      const okCleanup = await fetch(`${base}/api/provisioner/builds/cleanup`, {
        method: "POST",
        headers: { "Content-Type": "application/json", Cookie: `fmv_session=${adminCookie}` },
        body: JSON.stringify({ node_id: "eos", max_built_versions: 3 }),
      });
      assert.equal(okCleanup.status, 202);
      const okCleanupBody = (await okCleanup.json()) as { job: { job_id: string } };
      const dupCleanup = await fetch(`${base}/api/provisioner/builds/cleanup`, {
        method: "POST",
        headers: { "Content-Type": "application/json", Cookie: `fmv_session=${adminCookie}` },
        body: JSON.stringify({ node_id: "eos", max_built_versions: 3 }),
      });
      assert.equal(dupCleanup.status, 202);
      const dupCleanupBody = (await dupCleanup.json()) as { deduplicated?: boolean; job: { job_id: string } };
      assert.equal(dupCleanupBody.deduplicated, true);
      assert.equal(dupCleanupBody.job.job_id, okCleanupBody.job.job_id);

      // Verify security_audit_log recorded both admin actions
      const auditRows = store.listSecurityAuditLog({ limit: 20 });
      assert.ok(auditRows.some((r) => r.action === "provisioner.slot.evict_requested"));
      assert.ok(auditRows.some((r) => r.action === "provisioner.build_cache.cleanup_requested"));

      // Claim both jobs and expire their leases -> MUST NOT spawn reconcile jobs!
      const c1 = store.claimNextProvisionJob({ node_id: "eos", lanes: ["cleanup"], claimed_by: "prov-eos", lease_ttl_s: 1 });
      const c2 = store.claimNextProvisionJob({ node_id: "eos", lanes: ["cleanup"], claimed_by: "prov-eos", lease_ttl_s: 1 });
      assert.ok(c1 && c2);
      const expired = store.expireStaleProvisionLeases(new Date(Date.now() + 60_000).toISOString());
      assert.equal(expired.expired_jobs.length, 2);
      assert.equal(expired.spawned_reconcile_jobs.length, 0);

      // Admin-only reset-history requires explicit confirmation and preserves users & scenarios
      const badConfirm = await fetch(`${base}/api/admin/maintenance/reset-history`, {
        method: "POST",
        headers: { "Content-Type": "application/json", Cookie: `fmv_session=${adminCookie}` },
        body: JSON.stringify({ confirm: "NOPE" }),
      });
      assert.equal(badConfirm.status, 400);

      const nonAdminReset = await fetch(`${base}/api/admin/maintenance/reset-history`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ confirm: "RESET_EXECUTION_HISTORY" }),
      });
      assert.equal(nonAdminReset.status, 401);

      const memberReset = await fetch(`${base}/api/admin/maintenance/reset-history`, {
        method: "POST",
        headers: { "Content-Type": "application/json", Cookie: `fmv_session=${memberCookie}` },
        body: JSON.stringify({ confirm: "RESET_EXECUTION_HISTORY" }),
      });
      assert.equal(memberReset.status, 403);

      const apiTokReset = await fetch(`${base}/api/admin/maintenance/reset-history`, {
        method: "POST",
        headers: { "Content-Type": "application/json", Authorization: `Bearer ${apiTok}` },
        body: JSON.stringify({ confirm: "RESET_EXECUTION_HISTORY" }),
      });
      assert.equal(apiTokReset.status, 403);

      // Leased slot blocks reset-history with 409 Conflict
      const busyReset = await fetch(`${base}/api/admin/maintenance/reset-history`, {
        method: "POST",
        headers: { "Content-Type": "application/json", Cookie: `fmv_session=${adminCookie}` },
        body: JSON.stringify({ confirm: "RESET_EXECUTION_HISTORY" }),
      });
      assert.equal(busyReset.status, 409);

      // Release slot-2 back to warm_idle; reset-history now succeeds cleanly
      store.upsertProvisionSlot({
        node_id: "eos",
        slot_id: "valid-slot-2",
        compose_project: "fullmag-worktree-valid-slot-2-0123456789abcdef",
        state: "warm_idle",
        current_commit_sha: "b".repeat(40),
        frontend_ready: false,
        leased_attempt_id: null,
        leased_recorder_session_id: null,
        free_disk_bytes: 800 * 1024 ** 3,
        block_reason: null,
        updated_at: now,
      });

      const okReset = await fetch(`${base}/api/admin/maintenance/reset-history`, {
        method: "POST",
        headers: { "Content-Type": "application/json", Cookie: `fmv_session=${adminCookie}` },
        body: JSON.stringify({ confirm: "RESET_EXECUTION_HISTORY" }),
      });
      assert.equal(okReset.status, 200);
      const resetBody = (await okReset.json()) as { ok: boolean; report: { deleted_counts: Record<string, number> } };
      assert.equal(resetBody.ok, true);
      assert.ok((resetBody.report.deleted_counts.provision_jobs ?? 0) >= 2);
      assert.ok(store.listUsers().length >= 1, "users must be preserved by resetExecutionHistory");
      assert.ok(
        store.listSecurityAuditLog({ limit: 20 }).some((r) => r.action === "admin.maintenance.reset_history"),
        "reset-history must record an audit entry",
      );
    } finally {
      server.closeAllConnections();
      await new Promise<void>((resolve) => server.close(() => resolve()));
      store.close();
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("enqueues batch runs pinned to one resolved commit SHA and forces reuse_or_build after run #1", async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-batch-runs-"));
    const store = new TestLabStore({ dbPath: ":memory:", artifactsDir: dir });
    const server = createPortalServer({
      store,
      provisionerToken: "prov-secret",
      workerCredentials: [
        {
          token: "ui-worker-tok",
          worker_id: "runner-ui-http-claim",
          worker_type: "runner-ui",
          allowed_environment_ids: ["env-fullmag-ui", "env-app-ui"],
        },
      ],
    });
    await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
    const base = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;

    try {
      const masterSha = "c".repeat(40);
      store.upsertRemoteRefsBatch([
        {
          ref_name: "master",
          ref_kind: "branch",
          commit_sha: masterSha,
          commit_date: new Date().toISOString(),
          commit_title: "feat: latest master",
          source: "provisioner_git",
        },
      ]);

      const mkUiScenario = (id: string) =>
        store.createScenarioDraft({
          scenario_id: id,
          title: `UI ${id}`,
          goal: "Verify UI batch run",
          author: "tester",
          mode: "ui",
          ui_scope: "interface_only",
          test_level: "ui_e2e",
          product_area: "control_room",
          purposes: ["regression"],
          entrypoint_source: "export default async function() {}",
          steps: [{ step_id: "s1", action: "open" }],
          assertions: [
            {
              assertion_id: "a1",
              step_id: "s1",
              kind: "ui.visible",
              locator: { test_id: "viewport-canvas" },
              expected: true,
            },
          ],
        });
      mkUiScenario("ui-batch-a");
      mkUiScenario("ui-batch-b");

      const batchRes = await fetch(`${base}/api/runs/batch`, {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          "Idempotency-Key": "batch-idem-1",
        },
        body: JSON.stringify({
          scenario_ids: ["ui-batch-a", "ui-batch-b", "ui-batch-a", "missing-scenario"],
          target_ref_kind: "latest_remote_master",
          provision_mode: "rebuild",
        }),
      });
      assert.equal(batchRes.status, 202);
      const body = (await batchRes.json()) as BatchRunResponse;
      assert.equal(body.resolved_commit, masterSha);
      assert.equal(body.runs.length, 2);
      assert.equal(body.skipped.length, 1);
      assert.equal(body.skipped[0]?.scenario_id, "missing-scenario");
      assert.equal(body.runs[0]?.target_commit, masterSha);
      assert.equal(body.runs[1]?.target_commit, masterSha);
      assert.equal(body.runs[0]?.provision_mode, "rebuild");
      assert.equal(body.runs[1]?.provision_mode, "reuse_or_build");

      // Advance master ref; retrying with the same Idempotency-Key must replay original batch (200), not 409
      const nextMasterSha = "d".repeat(40);
      store.upsertRemoteRefsBatch([
        {
          ref_name: "master",
          ref_kind: "branch",
          commit_sha: nextMasterSha,
          commit_date: new Date().toISOString(),
          commit_title: "feat: newer master",
          source: "provisioner_git",
        },
      ]);
      const replayRes = await fetch(`${base}/api/runs/batch`, {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          "Idempotency-Key": "batch-idem-1",
        },
        body: JSON.stringify({
          scenario_ids: ["ui-batch-a", "ui-batch-b", "ui-batch-a", "missing-scenario"],
          target_ref_kind: "latest_remote_master",
          provision_mode: "rebuild",
        }),
      });
      assert.equal(replayRes.status, 200);
      const replayBody = (await replayRes.json()) as BatchRunResponse;
      assert.equal(replayBody.resolved_commit, masterSha);
      assert.deepEqual(
        replayBody.runs.map((r) => r.lab_run_id),
        body.runs.map((r) => r.lab_run_id),
      );

      // Reusing same Idempotency-Key with different scenario list must fail with 409 Conflict
      const conflictRes = await fetch(`${base}/api/runs/batch`, {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          "Idempotency-Key": "batch-idem-1",
        },
        body: JSON.stringify({
          scenario_ids: ["ui-batch-a"],
          target_ref_kind: "latest_remote_master",
          provision_mode: "rebuild",
        }),
      });
      assert.equal(conflictRes.status, 409);

      // Explicit incompatible environment_id must roll back the entire batch atomically (zero partial runs)
      const runsBeforeFail = store.listRuns().length;
      const badEnvRes = await fetch(`${base}/api/runs/batch`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          scenario_ids: ["ui-batch-a", "ui-batch-b"],
          environment_id: "env-fullmag-solver",
          target_ref_kind: "latest_remote_master",
        }),
      });
      assert.equal(badEnvRes.status, 400);
      assert.equal(store.listRuns().length, runsBeforeFail);

      // Provisioner remote-snapshot batches multiple commit diffs atomically
      const snapRes = await fetch(`${base}/api/provisioner/remote-snapshot`, {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          Authorization: "Bearer prov-secret",
        },
        body: JSON.stringify({
          diffs: [
            {
              base_sha: "1".repeat(40),
              head_sha: nextMasterSha,
              status: "ahead",
              ahead_by: 1,
              behind_by: 0,
              changed_files: ["testlab/a.ts"],
            },
            {
              base_sha: "2".repeat(40),
              head_sha: nextMasterSha,
              status: "ahead",
              ahead_by: 2,
              behind_by: 0,
              changed_files: ["testlab/b.ts"],
            },
          ],
        }),
      });
      assert.equal(snapRes.status, 200);
      const snapBody = (await snapRes.json()) as { diffs_upserted: number };
      assert.equal(snapBody.diffs_upserted, 2);
      assert.deepEqual(store.getCommitDiff("1".repeat(40), nextMasterSha)?.changed_files, ["testlab/a.ts"]);
      assert.deepEqual(store.getCommitDiff("2".repeat(40), nextMasterSha)?.changed_files, ["testlab/b.ts"]);

      // Regression guard for isClientDisconnected(): normal HTTP POST /api/workers/claim MUST succeed (200)
      const uiCaps = ["chromium", "playwright", "trace-zip", "solver-evidence-read", "fullmag-checkout-provision"];
      store.registerWorker({
        worker_id: "runner-ui-http-claim",
        worker_type: "runner-ui",
        node_id: "eos",
        supported_modes: ["ui"],
        capabilities: uiCaps,
        environment_ids: ["env-fullmag-ui", "env-app-ui"],
      });
      const claimHttpRes = await fetch(`${base}/api/workers/claim`, {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          Authorization: "Bearer ui-worker-tok",
        },
        body: JSON.stringify({
          worker_id: "runner-ui-http-claim",
          worker_type: "runner-ui",
          node_id: "eos",
          supported_modes: ["ui"],
          capabilities: uiCaps,
          environment_ids: ["env-fullmag-ui", "env-app-ui"],
        }),
      });
      assert.equal(claimHttpRes.status, 200);
      const claimHttpBody = (await claimHttpRes.json()) as { assignment: { attempt_id: string } };
      assert.ok(claimHttpBody.assignment?.attempt_id);
    } finally {
      server.closeAllConnections();
      await new Promise<void>((resolve) => server.close(() => resolve()));
      store.close();
      rmSync(dir, { recursive: true, force: true });
    }
  });
});

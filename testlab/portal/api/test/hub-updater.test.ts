import assert from "node:assert/strict";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import type { AddressInfo } from "node:net";
import os from "node:os";
import path from "node:path";
import { describe, it } from "node:test";

import { TestLabStore } from "@testlab/orchestration";

import { HubUpdaterController } from "../dist/hub-updater.js";
import { createPortalServer } from "../dist/server.js";

function createTestHubFixture() {
  const dir = mkdtempSync(path.join(os.tmpdir(), "fullmagvalid-updater-test-"));
  const store = new TestLabStore({
    dbPath: path.join(dir, "hub.sqlite"),
    artifactsDir: path.join(dir, "artifacts"),
  });
  const triggeredTasks: string[] = [];
  const buildFilePath = path.join(dir, ".hub-build.json");
  const statusFilePath = path.join(dir, "update-status.json");
  const settingsFilePath = path.join(dir, "update-settings.json");
  const logFilePath = path.join(dir, "updater.log");

  const controller = new HubUpdaterController({
    store,
    repo: "MateuszZelent/fullmag",
    serverStartedAt: "2026-12-08T10:00:00.000Z",
    platform: "win32",
    triggerTaskImpl: async (taskName) => {
      triggeredTasks.push(taskName);
    },
    config: {
      enabled: true,
      taskName: "FullMagValid-Updater",
      dataRoot: dir,
      appDir: dir,
      targetBranch: "master",
      buildFilePath,
      statusFilePath,
      settingsFilePath,
      logFilePath,
    },
  });

  return {
    dir,
    store,
    controller,
    triggeredTasks,
    buildFilePath,
    statusFilePath,
    settingsFilePath,
    logFilePath,
    cleanup() {
      store.close();
      rmSync(dir, { recursive: true, force: true });
    },
  };
}

describe("FullMagValid Hub Self-Update controller & strict admin API security", () => {
  it("flags updates only when testlab/** changed on master, guards dev branches, waits for idle queue, and never retry-loops failed SHAs", async () => {
    const fx = createTestHubFixture();
    try {
      const shaInstalled = "a".repeat(40);
      const shaNonTestlab = "b".repeat(40);
      const shaTestlabFix = "c".repeat(40);
      const shaTestlabNext = "d".repeat(40);

      writeFileSync(
        fx.buildFilePath,
        JSON.stringify({
          commit_sha: shaInstalled,
          branch: "master",
          source: "windows_installer",
          built_at: "2026-12-08T09:00:00.000Z",
        }),
        "utf8",
      );

      // 1. Non-testlab change on master -> NOT update_available
      fx.store.upsertRemoteRef({
        ref_name: "master",
        ref_kind: "branch",
        commit_sha: shaNonTestlab,
        commit_title: "perf(fdm): tune FFT kernel",
        source: "github_api",
      });
      fx.store.upsertCommitDiff({
        base_sha: shaInstalled,
        head_sha: shaNonTestlab,
        status: "ahead",
        ahead_by: 1,
        behind_by: 0,
        changed_files: ["crates/fullmag-fdm-cpu/src/demag.rs"],
        source: "github_api",
      });

      const nonHubSnap = fx.controller.getStatus();
      assert.equal(nonHubSnap.supported, true);
      assert.equal(nonHubSnap.update_available, false);
      assert.equal(nonHubSnap.auto_update_eligible, false);
      assert.equal(nonHubSnap.testlab_files_changed_total, 0);

      // 2. testlab/** change on master -> update_available & auto_update_eligible
      fx.store.upsertRemoteRef({
        ref_name: "master",
        ref_kind: "branch",
        commit_sha: shaTestlabFix,
        commit_title: "fix(testlab): debounce remote SSE updates",
        source: "github_api",
      });
      fx.store.upsertCommitDiff({
        base_sha: shaInstalled,
        head_sha: shaTestlabFix,
        status: "ahead",
        ahead_by: 2,
        behind_by: 0,
        changed_files: [
          "crates/fullmag-fdm-cpu/src/demag.rs",
          "testlab/portal/api/src/server.ts",
          "testlab/portal/web/src/App.tsx",
        ],
        source: "github_api",
      });

      const eligibleSnap = fx.controller.getStatus();
      assert.equal(eligibleSnap.update_available, true);
      assert.equal(eligibleSnap.auto_update_eligible, true);
      assert.equal(eligibleSnap.testlab_files_changed_total, 2);
      assert.deepEqual(eligibleSnap.testlab_files_changed, [
        "testlab/portal/api/src/server.ts",
        "testlab/portal/web/src/App.tsx",
      ]);

      // 3. Auto-update disabled by default
      assert.deepEqual(await fx.controller.maybeAutoUpdate(), {
        triggered: false,
        reason: "disabled",
      });

      // Enable auto-update with only_when_idle=true
      fx.controller.updateSettings({ auto_update_enabled: true, auto_update_only_when_idle: true });

      // Queue a scenario run so queue_busy=true -> maybeAutoUpdate defers
      fx.store.createScenarioDraft({
        scenario_id: "updater-idle-guard-scen",
        title: "Idle guard test",
        goal: "Keep queue non-empty",
        mode: "solver_headless",
        target: "solver-runtime-cpu",
        profile: "solver-cpu-default",
        steps: [{ step_id: "s1", action: "run" }],
        assertions: [
          { assertion_id: "a1", step_id: "s1", kind: "solver.completed" },
          {
            assertion_id: "a2",
            step_id: "s1",
            kind: "numeric.close",
            actual: { artifact: "result_summary.json", field: "mx" },
            reference: { field: "mx", source: "ref" },
            unit: "1",
            atol: 1e-3,
            rtol: 1e-3,
          },
        ],
      });
      const enq = fx.store.enqueueRun({
        scenario_id: "updater-idle-guard-scen",
        environment_id: "env-solver-cpu",
        force_rerun: true,
      });
      assert.deepEqual(await fx.controller.maybeAutoUpdate(), {
        triggered: false,
        reason: "queue_busy",
      });
      assert.equal(fx.triggeredTasks.length, 0);

      // Cancel run -> queue idle -> maybeAutoUpdate triggers FullMagValid-Updater once!
      fx.store.cancelRun(enq.run.lab_run_id, "clear queue");
      const autoRes = await fx.controller.maybeAutoUpdate();
      assert.equal(autoRes.triggered, true);
      assert.deepEqual(fx.triggeredTasks, ["FullMagValid-Updater"]);

      // Concurrent trigger while state=queued -> rejected with 409 HUB_UPDATE_IN_PROGRESS
      await assert.rejects(
        () => fx.controller.triggerUpdate("MateuszZelent"),
        (err: unknown) =>
          typeof err === "object" &&
          err !== null &&
          "statusCode" in err &&
          (err as { statusCode: number }).statusCode === 409,
      );

      // 4. Simulate rollback on shaTestlabFix -> auto-update MUST NOT retry-loop the same failed SHA
      writeFileSync(
        fx.statusFilePath,
        JSON.stringify({
          state: "rolled_back",
          triggered_by: "auto-updater",
          started_at: "2026-12-08T10:01:00.000Z",
          updated_at: "2026-12-08T10:02:00.000Z",
          finished_at: "2026-12-08T10:02:00.000Z",
          target_sha: shaTestlabFix,
          failed_target_sha: shaTestlabFix,
          error: "Healthcheck failed",
        }),
        "utf8",
      );
      assert.deepEqual(await fx.controller.maybeAutoUpdate(), {
        triggered: false,
        reason: "previously_failed_sha",
      });
      assert.equal(fx.triggeredTasks.length, 1);

      // Once a newer commit lands on master -> auto-update triggers again
      fx.store.upsertRemoteRef({
        ref_name: "master",
        ref_kind: "branch",
        commit_sha: shaTestlabNext,
        commit_title: "fix(testlab): resolve boot error",
        source: "github_api",
      });
      fx.store.upsertCommitDiff({
        base_sha: shaInstalled,
        head_sha: shaTestlabNext,
        status: "ahead",
        ahead_by: 3,
        behind_by: 0,
        changed_files: ["testlab/portal/api/src/main.ts"],
        source: "github_api",
      });
      const autoRes2 = await fx.controller.maybeAutoUpdate();
      assert.equal(autoRes2.triggered, true);
      assert.equal(fx.triggeredTasks.length, 2);

      // 5. Dev worktree branch protection: never auto-downgrade a feature branch to master
      writeFileSync(
        fx.buildFilePath,
        JSON.stringify({
          commit_sha: shaInstalled,
          branch: "antigravity/fullmagvalid-v2",
          source: "windows_installer",
          built_at: "2026-12-08T09:00:00.000Z",
        }),
        "utf8",
      );
      const devBranchSnap = fx.controller.getStatus();
      assert.equal(devBranchSnap.update_available, false);
      assert.equal(devBranchSnap.auto_update_eligible, false);
    } finally {
      fx.cleanup();
    }
  });

  it("enforces strict browser-session admin-only access on /api/admin/hub-update* routes", async () => {
    const fx = createTestHubFixture();
    const shaInstalled = "e".repeat(40);
    writeFileSync(
      fx.buildFilePath,
      JSON.stringify({
        commit_sha: shaInstalled,
        branch: "master",
        source: "windows_installer",
        built_at: "2026-12-08T09:30:00.000Z",
      }),
      "utf8",
    );

    const server = createPortalServer({
      store: fx.store,
      authMode: "github_oauth",
      publicOrigin: "https://valid.fullmag.mzelent.pl:8443",
      trustProxy: true,
      githubOAuth: {
        clientId: "cid",
        clientSecret: "csec",
        repo: "MateuszZelent/fullmag",
        allowedUsers: ["mateuszzelent", "collaborator"],
        sessionSecret: "s".repeat(64),
        sessionTtlSeconds: 3600,
      },
      hubUpdater: fx.controller,
    });

    await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
    const port = (server.address() as AddressInfo).port;
    const base = `http://127.0.0.1:${port}`;

    try {
      const admin = fx.store.upsertGitHubUser({
        github_id: 1,
        github_login: "MateuszZelent",
        role: "admin",
      });
      const member = fx.store.upsertGitHubUser({
        github_id: 2,
        github_login: "collaborator",
        role: "member",
      });
      const adminSession = fx.store.createUserSession(admin.user_id, 3600).rawToken;
      const memberSession = fx.store.createUserSession(member.user_id, 3600).rawToken;
      const operatorToken = fx.store.createApiToken({
        owner_user_id: admin.user_id,
        label: "ops-cli",
        scopes: ["operator"],
      }).rawToken;

      const httpsHeaders = { "X-Forwarded-Proto": "https" };

      // Health exposes installed hub_commit_sha
      const healthRes = await fetch(`${base}/api/health`, { headers: httpsHeaders });
      assert.equal(healthRes.status, 200);
      const healthBody = (await healthRes.json()) as { hub_commit_sha: string | null };
      assert.equal(healthBody.hub_commit_sha, shaInstalled);

      // Unauthenticated -> 401
      const anonRes = await fetch(`${base}/api/admin/hub-update/status`, { headers: httpsHeaders });
      assert.equal(anonRes.status, 401);

      // Operator API token -> 403 (API tokens must NEVER trigger or read admin hub update)
      const tokGetRes = await fetch(`${base}/api/admin/hub-update/status`, {
        headers: { ...httpsHeaders, Authorization: `Bearer ${operatorToken}` },
      });
      assert.equal(tokGetRes.status, 403);
      const tokPostRes = await fetch(`${base}/api/admin/hub-update`, {
        method: "POST",
        headers: { ...httpsHeaders, Authorization: `Bearer ${operatorToken}`, "Content-Type": "application/json" },
        body: "{}",
      });
      assert.equal(tokPostRes.status, 403);

      // Non-admin member browser session -> 403
      const memberRes = await fetch(`${base}/api/admin/hub-update/status`, {
        headers: { ...httpsHeaders, Cookie: `__Host-fmv_session=${memberSession}` },
      });
      assert.equal(memberRes.status, 403);

      // Admin browser session -> 200 status, 200 settings, 202 trigger, 409 duplicate
      const adminHeaders = {
        ...httpsHeaders,
        Cookie: `__Host-fmv_session=${adminSession}`,
        "Content-Type": "application/json",
      };
      const stRes = await fetch(`${base}/api/admin/hub-update/status`, { headers: adminHeaders });
      assert.equal(stRes.status, 200);
      const stBody = (await stRes.json()) as { update: { installed_commit_sha: string; supported: boolean } };
      assert.equal(stBody.update.installed_commit_sha, shaInstalled);
      assert.equal(stBody.update.supported, true);

      const patchRes = await fetch(`${base}/api/admin/hub-update/settings`, {
        method: "PATCH",
        headers: adminHeaders,
        body: JSON.stringify({ auto_update_enabled: true, auto_update_only_when_idle: false }),
      });
      assert.equal(patchRes.status, 200);
      const patchBody = (await patchRes.json()) as {
        update: { auto_update_enabled: boolean; auto_update_only_when_idle: boolean };
      };
      assert.equal(patchBody.update.auto_update_enabled, true);
      assert.equal(patchBody.update.auto_update_only_when_idle, false);

      const trigRes = await fetch(`${base}/api/admin/hub-update`, {
        method: "POST",
        headers: adminHeaders,
        body: "{}",
      });
      assert.equal(trigRes.status, 202);
      assert.deepEqual(fx.triggeredTasks, ["FullMagValid-Updater"]);

      const dupRes = await fetch(`${base}/api/admin/hub-update`, {
        method: "POST",
        headers: adminHeaders,
        body: "{}",
      });
      assert.equal(dupRes.status, 409);
    } finally {
      server.close();
      fx.cleanup();
    }
  });
});

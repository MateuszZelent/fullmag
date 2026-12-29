import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import type { AddressInfo } from "node:net";
import os from "node:os";
import path from "node:path";
import { DatabaseSync } from "node:sqlite";
import { describe, it } from "node:test";
import { fileURLToPath } from "node:url";

import { TestLabStore } from "@testlab/orchestration";

import { GitHubRemoteSync } from "../dist/github-sync.js";
import { HubUpdaterController, triggerWindowsTask } from "../dist/hub-updater.js";
import { createPortalServer } from "../dist/server.js";

function createTestHubFixture(options?: { readonly nowMs?: () => number; readonly targetBranch?: string; readonly onTrigger?: () => Promise<void> }) {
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
    nowMs: options?.nowMs,
    triggerTaskImpl: async (taskName) => {
      triggeredTasks.push(taskName);
      await options?.onTrigger?.();
    },
    config: {
      enabled: true,
      taskName: "FullMagValid-Updater",
      dataRoot: dir,
      appDir: dir,
      targetBranch: options?.targetBranch ?? "master",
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

function prepareAutoLaunch(fx: ReturnType<typeof createTestHubFixture>) {
  const installed = "a".repeat(40);
  const head = "b".repeat(40);
  writeFileSync(fx.buildFilePath, JSON.stringify({ commit_sha: installed, branch: "master" }));
  fx.store.upsertRemoteRef({ ref_name: "master", ref_kind: "branch", commit_sha: head, source: "github_api" });
  fx.store.upsertCommitDiff({
    base_sha: installed, head_sha: head, status: "ahead", ahead_by: 1, behind_by: 0,
    changed_files: ["testlab/portal/api/src/hub-updater.ts"], source: "github_api",
  });
  fx.controller.updateSettings({ auto_update_enabled: true, auto_update_only_when_idle: true });
  return head;
}

describe("FullMagValid Hub Self-Update controller & strict admin API security", () => {
  it("uses the native scheduler with a literal root task name and a bounded startup timeout", async () => {
    const calls: unknown[] = [];
    const run = async (...args: unknown[]) => { calls.push(args); };
    await triggerWindowsTask("FullMagValid-Updater", run, "D:\\Windows");
    assert.deepEqual(calls, [[
      "D:\\Windows\\System32\\schtasks.exe", ["/Run", "/TN", "\\FullMagValid-Updater"],
      { timeout: 60_000, windowsHide: true },
    ]]);
    for (const name of ["", "Folder\\name", "task /I", "x' | exit", "../other", "/?"]) {
      await assert.rejects(triggerWindowsTask(name, run, "D:\\Windows"));
    }
    await assert.rejects(triggerWindowsTask("FullMagValid-Updater", run, "relative"));
    assert.equal(calls.length, 1);
  });

  it("rechecks settings, live locks and queue before the single delayed retry of an unconfirmed auto launch", async () => {
    let now = Date.parse("2026-12-14T10:00:00Z");
    const fx = createTestHubFixture({
      nowMs: () => now,
      onTrigger: async () => { throw Object.assign(new Error("scheduler timeout"), { killed: true }); },
    });
    try {
      const head = prepareAutoLaunch(fx);
      const readStatus = () => JSON.parse(readFileSync(fx.statusFilePath, "utf8"));
      await assert.rejects(fx.controller.maybeAutoUpdate(), { code: "HUB_UPDATE_TRIGGER_FAILED" });
      assert.equal(readStatus().state, "queued");
      assert.match(readStatus().error, /ponowi/i);
      assert.equal(fx.controller.getStatus().last_failed_target_sha, null);
      now += 119_999;
      assert.equal((await fx.controller.maybeAutoUpdate()).triggered, false);
      now++;
      fx.controller.updateSettings({ auto_update_enabled: false });
      assert.equal((await fx.controller.maybeAutoUpdate()).reason, "disabled");
      fx.controller.updateSettings({ auto_update_enabled: true });
      const lockFile = path.join(fx.dir, "data", "update.lock");
      mkdirSync(path.dirname(lockFile), { recursive: true });
      writeFileSync(lockFile, JSON.stringify({ operation: "update", pid: process.pid }));
      assert.equal((await fx.controller.maybeAutoUpdate()).reason, "in_progress");
      rmSync(lockFile);
      const snapshot = fx.store.getStatusSnapshot.bind(fx.store);
      fx.store.getStatusSnapshot = (started) => {
        const status = snapshot(started);
        return { ...status, counts: { ...status.counts, queue_reconciling: 1 } };
      };
      assert.equal((await fx.controller.maybeAutoUpdate()).reason, "queue_busy");
      assert.equal(fx.triggeredTasks.length, 1);
      fx.store.getStatusSnapshot = snapshot;
      await assert.rejects(fx.controller.maybeAutoUpdate(), { code: "HUB_UPDATE_TRIGGER_FAILED" });
      assert.equal(readStatus().failed_target_sha, head);
      assert.equal(readStatus().state, "failed");
      now += 3_600_000;
      assert.equal((await fx.controller.maybeAutoUpdate()).reason, "previously_failed_sha");
      assert.equal(fx.triggeredTasks.length, 2);
    } finally { fx.cleanup(); }
  });

  it("leaves a real updater's progress or rollback intact when the launcher reports an error late", async () => {
    for (const state of ["building", "rolled_back", "succeeded"]) {
      const fx = createTestHubFixture({
        onTrigger: async () => {
          const queued = JSON.parse(readFileSync(fx.statusFilePath, "utf8"));
          writeFileSync(fx.statusFilePath, JSON.stringify({
            ...queued, state, failed_target_sha: state === "rolled_back" ? queued.target_sha : null,
          }));
          throw Object.assign(new Error("late scheduler exit"), { killed: true });
        },
      });
      try {
        prepareAutoLaunch(fx);
        await fx.controller.maybeAutoUpdate();
        assert.equal(JSON.parse(readFileSync(fx.statusFilePath, "utf8")).state, state);
        assert.equal(fx.triggeredTasks.length, 1);
      } finally { fx.cleanup(); }
    }
  });

  it("never retries an access denial or a timed-out manual request as an automatic launch", async () => {
    for (const manual of [true, false]) {
      const fx = createTestHubFixture({
        onTrigger: async () => { throw Object.assign(new Error("launch failed"), { killed: manual }); },
      });
      try {
        const head = prepareAutoLaunch(fx);
        await assert.rejects(manual ? fx.controller.triggerUpdate("admin") : fx.controller.maybeAutoUpdate(),
          { code: "HUB_UPDATE_TRIGGER_FAILED" });
        assert.equal(fx.controller.getStatus().last_failed_target_sha, head);
        assert.equal((await fx.controller.maybeAutoUpdate()).reason, "previously_failed_sha");
        assert.equal(fx.triggeredTasks.length, 1);
      } finally { fx.cleanup(); }
    }
  });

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

      // The portal is already running while install-hub.ps1 still checks HTTPS.
      // Queuing an update then could leave a phantom request until the stale-state timeout.
      const lockFile = path.join(fx.dir, "data", "update.lock");
      mkdirSync(path.dirname(lockFile), { recursive: true });
      writeFileSync(lockFile, JSON.stringify({ operation: "install", pid: process.pid }));
      assert.equal(fx.controller.getStatus().updater_state, "verifying");
      assert.deepEqual(await fx.controller.maybeAutoUpdate(), { triggered: false, reason: "in_progress" });
      await assert.rejects(fx.controller.triggerUpdate("admin"), { code: "HUB_UPDATE_IN_PROGRESS" });
      assert.equal(existsSync(fx.statusFilePath), false);
      assert.deepEqual(fx.triggeredTasks, []);
      writeFileSync(lockFile, JSON.stringify({ operation: "install", pid: 2147483647 }));
      assert.equal(fx.controller.getStatus().in_progress, false);
      rmSync(lockFile);

      // The installer can win between the initial check and the queued write.
      const readRef = fx.store.getRemoteRef.bind(fx.store);
      fx.store.getRemoteRef = (refName) => {
        writeFileSync(lockFile, JSON.stringify({ operation: "install", pid: process.pid }));
        return readRef(refName);
      };
      await assert.rejects(fx.controller.triggerUpdate("admin"), { code: "HUB_UPDATE_IN_PROGRESS" });
      fx.store.getRemoteRef = readRef;
      rmSync(lockFile);
      const interrupted = fx.controller.getStatus();
      assert.equal(interrupted.updater_state, "idle");
      assert.equal(interrupted.last_target_sha, null);
      assert.equal(interrupted.last_failed_target_sha, null);
      assert.deepEqual(fx.triggeredTasks, []);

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

      // Reconciliation retains the worker lease until the attempt is resolved.
      const fixtureDb = new DatabaseSync(path.join(fx.dir, "hub.sqlite"));
      try {
        fixtureDb.exec("UPDATE run_attempts SET status = 'reconciling' WHERE status = 'queued'");
        assert.deepEqual(await fx.controller.maybeAutoUpdate(), {
          triggered: false,
          reason: "queue_busy",
        });
        assert.equal(fx.controller.getStatus().queue_running, 1);
        fixtureDb.exec("UPDATE run_attempts SET status = 'queued' WHERE status = 'reconciling'");
      } finally {
        fixtureDb.close();
      }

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

      // The first commit that changes testlab since the rollback triggers another attempt.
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
      fx.store.upsertCommitDiff({
        base_sha: shaTestlabFix,
        head_sha: shaTestlabNext,
        status: "ahead",
        ahead_by: 1,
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

  it("checks both Hub comparisons in the first batch even when they are also old scenario revisions", async () => {
    const fx = createTestHubFixture();
    try {
      const installed = "a".repeat(40);
      const rejected = "b".repeat(40);
      const head = "c".repeat(40);
      writeFileSync(fx.buildFilePath, JSON.stringify({ commit_sha: installed, branch: "master" }));
      writeFileSync(fx.statusFilePath, JSON.stringify({ state: "rolled_back", failed_target_sha: rejected }));
      fx.store.upsertRemoteRef({ ref_name: "master", ref_kind: "branch", commit_sha: head, source: "github_api" });
      const history = Array.from({ length: 20 }, (_, i) => i.toString(16).padStart(40, "0"));
      fx.store.getMissingDiffPairs = () =>
        [...history, installed, rejected].map((base_sha) => ({ base_sha, head_sha: head }));
      const requests: string[] = [];
      const sync = new GitHubRemoteSync({
        store: fx.store,
        config: { repo: "MateuszZelent/fullmag", token: "fixture", syncIntervalS: 60 },
        getExtraDiffBaseShas: () => fx.controller.getUpdateDiffBaseShas(),
        fetchImpl: async (url) => {
          requests.push(new URL(String(url)).pathname.split("/compare/")[1]);
          return Response.json({ status: "ahead", ahead_by: 1, files: [{ filename: "testlab/package.json" }] });
        },
      });

      const result = await sync.syncMissingDiffs("master", 3);
      assert.equal(result.diffsSynced, 3);
      assert.deepEqual(requests, [installed, rejected, history[0]].map((sha) => sha + "..." + head));
      assert.equal(fx.controller.getStatus().auto_update_eligible, true);
    } finally {
      fx.cleanup();
    }
  });

  it("recovers both incomplete Hub comparisons through the provisioner before allowing an idle update", async () => {
    const targetBranch = "release/hub";
    const fx = createTestHubFixture({ targetBranch });
    const server = createPortalServer({ store: fx.store, hubUpdater: fx.controller, provisionerToken: "fixture" });
    try {
      await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
      const origin = "http://127.0.0.1:" + (server.address() as AddressInfo).port;
      const snapshot = async (diffs: object[] = []) => {
        const res = await fetch(origin + "/api/provisioner/remote-snapshot", {
          method: "POST",
          headers: { Authorization: "Bearer fixture", "Content-Type": "application/json" },
          body: JSON.stringify({ diffs }),
        });
        assert.equal(res.status, 200);
        return (await res.json() as { missing_diffs: { base_sha: string; head_sha: string }[] }).missing_diffs;
      };
      const installed = "a".repeat(40);
      const rejected = "b".repeat(40);
      const head = "c".repeat(40);
      const master = "d".repeat(40);
      writeFileSync(fx.buildFilePath, JSON.stringify({ commit_sha: installed, branch: targetBranch }));
      writeFileSync(fx.statusFilePath, JSON.stringify({ state: "rolled_back", failed_target_sha: rejected }));
      fx.controller.updateSettings({ auto_update_enabled: true });
      for (const [ref_name, commit_sha] of [[targetBranch, head], ["master", master]]) {
        fx.store.upsertRemoteRef({ ref_name, ref_kind: "branch", commit_sha, source: "github_api" });
      }
      const history = Array.from({ length: 15 }, (_, i) => ({
        base_sha: i.toString(16).padStart(40, "0"), head_sha: master,
      }));
      fx.store.getMissingDiffPairs = () => history;
      const pairs = [installed, rejected].map(base_sha => ({ base_sha, head_sha: head }));
      assert.deepEqual(await snapshot(), [...pairs, ...history]);
      const partial = Array.from({ length: 300 }, (_, i) => "docs/" + i + ".md");
      for (const pair of pairs) {
        fx.store.upsertCommitDiff({
          ...pair, status: "unknown", ahead_by: 3, behind_by: 0, changed_files: partial, source: "github_api",
        });
      }
      assert.equal((await fx.controller.maybeAutoUpdate()).triggered, false);
      assert.deepEqual(await snapshot(), [...pairs, ...history]);
      const complete = pairs.map(pair => ({
        ...pair, status: "ahead", ahead_by: 3, behind_by: 0, changed_files: [...partial, "testlab/package.json"],
      }));
      assert.deepEqual(await snapshot([complete[0]]), [pairs[1], ...history]);
      assert.equal((await fx.controller.maybeAutoUpdate()).triggered, false);
      assert.deepEqual(await snapshot([complete[1]]), history);
      assert.equal((await fx.controller.maybeAutoUpdate()).triggered, true);
      assert.deepEqual(fx.triggeredTasks, ["FullMagValid-Updater"]);
    } finally {
      await new Promise<void>(resolve => server.close(() => resolve()));
      fx.cleanup();
    }
  });

  it("does not mistake the legacy provisioner output limit for a complete Git diff", async () => {
    const fx = createTestHubFixture();
    try {
      // The next omitted path could be the first file under testlab/.
      const paths = Array.from({ length: 2048 }, (_, i) => ("docs/" + i + "-").padEnd(124, "a") + ".md");
      assert.equal(paths.join("\n").length + 1, 256 * 1024);
      const sync = new GitHubRemoteSync({
        store: fx.store,
        config: { repo: "MateuszZelent/fullmag", token: "fixture", syncIntervalS: 60 },
        fetchImpl: async () => Response.json({
          status: "ahead", ahead_by: 1, files: paths.slice(0, 300).map(filename => ({ filename })),
        }),
        resolveTruncatedDiffViaFastRpc: async () => paths,
      });
      const result = await sync.compareCommits("a".repeat(40), "b".repeat(40));
      assert.equal(result?.status, "unknown");
      assert.equal(result?.source, "github_api");
    } finally {
      fx.cleanup();
    }
  });

  it("keeps a full Git comparison received during a truncated GitHub request", async () => {
    const fx = createTestHubFixture();
    try {
      const base = "1".repeat(40);
      const head = "2".repeat(40);
      const sync = new GitHubRemoteSync({
        store: fx.store,
        config: { repo: "MateuszZelent/fullmag", token: "fixture", syncIntervalS: 60 },
        fetchImpl: async () => {
          fx.store.upsertCommitDiff({
            base_sha: base, head_sha: head, status: "ahead", ahead_by: 3, behind_by: 0,
            changed_files: ["testlab/package.json"], source: "provisioner_git",
          });
          return Response.json({ status: "ahead", ahead_by: 3,
            files: Array.from({ length: 300 }, (_, i) => ({ filename: "docs/" + i + ".md" })) });
        },
      });
      const result = await sync.compareCommits(base, head);
      assert.equal(result?.status, "ahead");
      assert.equal(fx.store.getCommitDiff(base, head)?.source, "provisioner_git");
    } finally {
      fx.cleanup();
    }
  });

  it("does not rebuild the same rejected Hub package after an unrelated merge", async () => {
    const fx = createTestHubFixture();
    try {
      const failed = prepareAutoLaunch(fx);
      const installed = fx.controller.getInstalledCommitSha()!;
      const head = "c".repeat(40);
      writeFileSync(fx.statusFilePath, JSON.stringify({
        state: "failed", target_sha: failed, failed_target_sha: failed, build_rejected: true,
      }));
      fx.store.upsertRemoteRef({ ref_name: "master", ref_kind: "branch", commit_sha: head, source: "github_api" });
      fx.store.upsertCommitDiff({
        base_sha: installed, head_sha: head, status: "ahead", ahead_by: 2, behind_by: 0,
        changed_files: ["testlab/portal/api/src/hub-updater.ts", "apps/control-room/src/home.tsx"], source: "github_api",
      });

      // The installed-to-head diff still contains the previous update.
      assert.equal((await fx.controller.maybeAutoUpdate()).triggered, false);
      const pair = { base_sha: failed, head_sha: head };
      assert.deepEqual(fx.controller.getPendingGitComparisons(), [pair]);
      fx.store.upsertCommitDiff({
        ...pair, status: "unknown", ahead_by: 1, behind_by: 0,
        changed_files: ["testlab/package.json"], source: "github_api",
      });
      assert.equal((await fx.controller.maybeAutoUpdate()).triggered, false);
      assert.deepEqual(fx.controller.getPendingGitComparisons(), [pair]);
      fx.store.upsertCommitDiff({
        ...pair, status: "ahead", ahead_by: 1, behind_by: 0,
        changed_files: ["apps/control-room/src/home.tsx"], source: "provisioner_git",
      });
      const snap = fx.controller.getStatus();
      assert.equal(snap.update_available, true);
      assert.equal(snap.auto_update_eligible, false);
      assert.match(snap.update_reason, /testlab.*ręcznie/);
      assert.equal((await fx.controller.maybeAutoUpdate()).triggered, false);
      assert.deepEqual(fx.triggeredTasks, []);
      await fx.controller.triggerUpdate("admin");
      assert.deepEqual(fx.triggeredTasks, ["FullMagValid-Updater"]);
    } finally {
      fx.cleanup();
    }
  });

  it("can recover on a later commit after a slow backup leaves too little time to swap", async () => {
    const fx = createTestHubFixture();
    try {
      const failed = prepareAutoLaunch(fx);
      writeFileSync(fx.statusFilePath, JSON.stringify({
        state: "failed", target_sha: failed, failed_target_sha: failed, error: "Insufficient time for rollback",
      }));
      assert.equal((await fx.controller.maybeAutoUpdate()).reason, "previously_failed_sha");
      const head = "c".repeat(40);
      fx.store.upsertRemoteRef({ ref_name: "master", ref_kind: "branch", commit_sha: head, source: "github_api" });
      fx.store.upsertCommitDiff({
        base_sha: fx.controller.getInstalledCommitSha()!, head_sha: head, status: "ahead", ahead_by: 2, behind_by: 0,
        changed_files: ["testlab/portal/api/src/hub-updater.ts", "apps/control-room/src/home.tsx"], source: "github_api",
      });
      fx.store.upsertCommitDiff({
        base_sha: failed, head_sha: head, status: "ahead", ahead_by: 1, behind_by: 0,
        changed_files: ["apps/control-room/src/home.tsx"], source: "github_api",
      });
      assert.equal((await fx.controller.maybeAutoUpdate()).triggered, true);
      assert.deepEqual(fx.triggeredTasks, ["FullMagValid-Updater"]);
    } finally {
      fx.cleanup();
    }
  });

  it("does not automatically redeploy a rolled-back Hub after unrelated commits", async () => {
    const targetBranch = "release/hub";
    const fx = createTestHubFixture({ targetBranch });
    try {
      const installed = "a".repeat(40);
      const rolledBack = "b".repeat(40);
      const head = "c".repeat(40);
      writeFileSync(fx.buildFilePath, JSON.stringify({ commit_sha: installed, branch: targetBranch }));
      writeFileSync(fx.statusFilePath, JSON.stringify({ state: "rolled_back", failed_target_sha: rolledBack }));
      fx.controller.updateSettings({ auto_update_enabled: true });
      fx.store.upsertCommitDiff({
        base_sha: installed,
        head_sha: head,
        status: "ahead",
        ahead_by: 2,
        behind_by: 0,
        changed_files: ["testlab/portal/api/src/main.ts", "src/solver.cpp"],
        source: "github_api",
      });

      const requests: string[] = [];
      const sync = new GitHubRemoteSync({
        store: fx.store,
        config: { repo: "MateuszZelent/fullmag", token: "fixture", syncIntervalS: 60 },
        extraDiffRefName: targetBranch,
        getExtraDiffBaseShas: () => fx.controller.getUpdateDiffBaseShas(),
        fetchImpl: async (url) => {
          const endpoint = new URL(String(url)).pathname;
          if (endpoint.endsWith("/commits/master")) return Response.json({ sha: installed });
          if (endpoint.endsWith("/commits/release%2Fhub")) return Response.json({ sha: head });
          if (endpoint.endsWith("/pulls")) return Response.json([]);
          if (endpoint.endsWith("/branches")) {
            return Response.json(Array.from({ length: 25 }, (_, i) => ({ name: "dev-" + i, commit: { sha: installed } })));
          }
          requests.push(String(url));
          return Response.json({ status: "ahead", ahead_by: 1, behind_by: 0, files: [{ filename: "src/solver.cpp" }] });
        },
      });
      // The configured target may be absent from the first page of branches.
      assert.deepEqual((await sync.syncRemoteRefs()).errors, []);
      assert.equal(fx.controller.getStatus().remote_commit_sha, head);
      // The installed-to-head comparison alone cannot establish that the package changed.
      assert.equal((await fx.controller.maybeAutoUpdate()).triggered, false);
      await sync.syncMissingDiffs();
      assert.deepEqual(requests, [`https://api.github.com/repos/MateuszZelent/fullmag/compare/${rolledBack}...${head}`]);
      const snap = fx.controller.getStatus();
      assert.equal(snap.update_available, true);
      assert.equal(snap.auto_update_eligible, false);
      assert.equal((await fx.controller.maybeAutoUpdate()).triggered, false);

      // A partial comparison also cannot authorize an automatic retry.
      fx.store.upsertCommitDiff({
        base_sha: rolledBack,
        head_sha: head,
        status: "unknown",
        ahead_by: 1,
        behind_by: 0,
        changed_files: ["testlab/portal/api/src/main.ts"],
        source: "github_api",
      });
      assert.equal((await fx.controller.maybeAutoUpdate()).triggered, false);
      assert.deepEqual(fx.triggeredTasks, []);
      await fx.controller.triggerUpdate("MateuszZelent");
      assert.deepEqual(fx.triggeredTasks, ["FullMagValid-Updater"]);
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

      // Replacing a directory must not make an old process claim the next build.
      writeFileSync(fx.buildFilePath, JSON.stringify({ commit_sha: "f".repeat(40), branch: "master" }));
      const healthRes = await fetch(`${base}/api/health`, { headers: httpsHeaders });
      assert.equal(healthRes.status, 200);
      const healthBody = (await healthRes.json()) as { hub_commit_sha: string | null; hub_built_at: string | null };
      assert.equal(healthBody.hub_commit_sha, shaInstalled);
      assert.equal(healthBody.hub_built_at, "2026-12-08T09:30:00.000Z");
      writeFileSync(fx.buildFilePath, JSON.stringify({ commit_sha: shaInstalled, branch: "master" }));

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

  it("prevents infinite retry loops when an active updater run goes stale/timed-out while still allowing manual retry or newer commits", async () => {
    const startedAt = "2026-12-11T09:00:00.000Z";
    const staleAfterMs = 65 * 60 * 1000;
    let clockMs = Date.parse(startedAt) + staleAfterMs - 1;
    const fx = createTestHubFixture({ nowMs: () => clockMs });
    try {
      const shaInstalled = "1".repeat(40);
      const shaStuck = "2".repeat(40);
      const shaNext = "3".repeat(40);

      writeFileSync(
        fx.buildFilePath,
        JSON.stringify({
          commit_sha: shaInstalled,
          branch: "master",
          source: "windows_installer",
          built_at: "2026-12-11T08:00:00.000Z",
        }),
        "utf8",
      );
      fx.store.upsertRemoteRef({
        ref_name: "master",
        ref_kind: "branch",
        commit_sha: shaStuck,
        commit_title: "feat(testlab): studio redesign",
        source: "github_api",
      });
      fx.store.upsertCommitDiff({
        base_sha: shaInstalled,
        head_sha: shaStuck,
        status: "ahead",
        ahead_by: 1,
        behind_by: 0,
        changed_files: ["testlab/portal/web/src/App.tsx"],
        source: "github_api",
      });
      fx.controller.updateSettings({ auto_update_enabled: true, auto_update_only_when_idle: true });

      // The scheduler limits the entire job, even when it reached a new phase shortly before termination.
      writeFileSync(
        fx.statusFilePath,
        JSON.stringify({
          state: "backing_up",
          triggered_by: "auto-updater",
          started_at: startedAt,
          updated_at: "2026-12-11T09:47:00.000Z",
          finished_at: null,
          target_sha: shaStuck,
          failed_target_sha: null,
          error: null,
        }),
        "utf8",
      );

      // Keep the entire 60-minute task window plus its grace period free of duplicate starts.
      assert.equal(fx.controller.getStatus().updater_state, "backing_up");
      assert.deepEqual(await fx.controller.maybeAutoUpdate(), { triggered: false, reason: "in_progress" });
      await assert.rejects(fx.controller.triggerUpdate("admin"), { code: "HUB_UPDATE_IN_PROGRESS" });

      clockMs += 1; // Exactly 65 minutes from launch, even with a more recent phase change.
      // An operator may allow a longer task. The UI must show the live owner's
      // stage without fabricating a failed release or an interrupted-update error.
      const lockFile = path.join(fx.dir, "data", "update.lock");
      mkdirSync(path.dirname(lockFile), { recursive: true });
      writeFileSync(lockFile, JSON.stringify({ operation: "update", pid: process.pid }));
      const live = fx.controller.getStatus();
      assert.equal(live.in_progress, true);
      assert.equal(live.updater_state, "backing_up");
      assert.equal(live.last_failed_target_sha, null);
      assert.equal(live.last_error, null);
      assert.deepEqual(await fx.controller.maybeAutoUpdate(), { triggered: false, reason: "in_progress" });
      await assert.rejects(fx.controller.triggerUpdate("admin"), { code: "HUB_UPDATE_IN_PROGRESS" });
      rmSync(lockFile);

      const staleSnap = fx.controller.getStatus();
      assert.equal(staleSnap.in_progress, false);
      assert.equal(staleSnap.updater_state, "failed");
      assert.equal(staleSnap.last_failed_target_sha, shaStuck);
      assert.match(staleSnap.last_error ?? "", /backing_up/);

      // Auto-updater must persist failed state and refuse to retry-loop the same SHA
      const auto1 = await fx.controller.maybeAutoUpdate();
      assert.deepEqual(auto1, { triggered: false, reason: "previously_failed_sha" });
      assert.equal(fx.triggeredTasks.length, 0);

      const persistedAfter = JSON.parse(readFileSync(fx.statusFilePath, "utf8")) as {
        state: string;
        failed_target_sha: string | null;
      };
      assert.equal(persistedAfter.state, "failed");
      assert.equal(persistedAfter.failed_target_sha, shaStuck);

      // Manual operator trigger STILL succeeds immediately
      await fx.controller.triggerUpdate("MateuszZelent");
      assert.equal(fx.triggeredTasks.length, 1);

      // Advance clock past stale window again, then land a NEW commit -> auto-update triggers
      clockMs += staleAfterMs;
      fx.store.upsertRemoteRef({
        ref_name: "master",
        ref_kind: "branch",
        commit_sha: shaNext,
        commit_title: "fix(testlab): updater timeout",
        source: "github_api",
      });
      fx.store.upsertCommitDiff({
        base_sha: shaInstalled,
        head_sha: shaNext,
        status: "ahead",
        ahead_by: 2,
        behind_by: 0,
        changed_files: ["testlab/deploy/windows/update-hub.ps1"],
        source: "github_api",
      });
      const autoNext = await fx.controller.maybeAutoUpdate();
      assert.equal(autoNext.triggered, true);
      assert.equal(fx.triggeredTasks.length, 2);

      // The app stamp can be written before either readiness probe. It is not a success receipt.
      clockMs += staleAfterMs;
      writeFileSync(
        fx.buildFilePath,
        JSON.stringify({
          commit_sha: shaNext,
          branch: "master",
          source: "windows_installer",
          built_at: "2026-12-11T11:10:00.000Z",
        }),
        "utf8",
      );
      const recoveredSnap = fx.controller.getStatus();
      assert.equal(recoveredSnap.updater_state, "failed");
      assert.equal(recoveredSnap.last_failed_target_sha, shaNext);
      assert.match(recoveredSnap.last_error ?? "", /HTTPS/);
      assert.equal((await fx.controller.maybeAutoUpdate()).triggered, false);
      const persistedFailure = JSON.parse(readFileSync(fx.statusFilePath, "utf8"));
      assert.equal(persistedFailure.state, "failed");
      assert.equal(persistedFailure.failed_target_sha, shaNext);
      assert.equal((await fx.controller.triggerUpdate("admin")).updater_state, "queued");
      assert.equal(fx.triggeredTasks.length, 3);
    } finally {
      fx.cleanup();
    }
  });

  it("publishes a standalone Windows Hub backup with committed WAL data and rejects missing inputs", () => {
    const hereDir = path.dirname(fileURLToPath(import.meta.url));
    const ps1Path = path.resolve(hereDir, "../../../deploy/windows/update-hub.ps1");
    const ps1Source = readFileSync(ps1Path, "utf8");
    assert.match(ps1Source, /\$ProgressPreference\s*=\s*"SilentlyContinue"/);
    assert.doesNotMatch(ps1Source, /\\"''\\"/, "must not contain broken PS 5.1 backslash quote escaping");

    const hereStringMatch = ps1Source.match(/\$backupScriptBody\s*=\s*@'\r?\n([\s\S]*?)\r?\n'@/);
    assert.ok(hereStringMatch && hereStringMatch[1], "expected single-quoted here-string $backupScriptBody in update-hub.ps1");

    const dir = mkdtempSync(path.join(os.tmpdir(), "fullmagvalid-sqlbackup-test-"));
    try {
      const srcDbPath = path.join(dir, "source.sqlite");
      const dstDbPath = path.join(dir, "pre-update's-backup.sqlite");
      const scriptPath = path.join(dir, "sqlite-backup.cjs");

      const store = new TestLabStore({
        dbPath: srcDbPath,
        artifactsDir: path.join(dir, "artifacts"),
      });
      store.close();

      writeFileSync(scriptPath, hereStringMatch[1], "utf8");
      const backup = (src: string, dst: string) =>
        execFileSync(process.execPath, ["--no-warnings", scriptPath, src, dst], { stdio: "pipe" });
      const missing = path.join(dir, "missing.sqlite");
      assert.throws(() => backup(missing, dstDbPath));
      assert.equal(existsSync(missing), false);
      assert.equal(existsSync(dstDbPath), false);
      const writer = new DatabaseSync(srcDbPath);
      try {
        writer.exec("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0");
        writer.exec("CREATE TABLE probe(value TEXT); INSERT INTO probe VALUES ('committed')");
        writer.exec("BEGIN; INSERT INTO probe VALUES ('pending')");
        backup(srcDbPath, dstDbPath);
        writer.exec("COMMIT");
        assert.throws(() => backup(srcDbPath, dstDbPath));
      } finally {
        writer.close();
      }
      assert.equal(existsSync(dstDbPath), true);
      assert.equal(existsSync(dstDbPath + "-wal"), false);
      assert.equal(existsSync(dstDbPath + "-journal"), false);
      const verifyDb = new DatabaseSync(dstDbPath);
      try {
        const integrity = verifyDb.prepare("PRAGMA integrity_check").get() as { integrity_check: string };
        assert.equal(integrity.integrity_check, "ok");
        assert.deepEqual(verifyDb.prepare("SELECT value FROM probe").all().map(row => row.value), ["committed"]);
      } finally {
        verifyDb.close();
      }
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("uses mapped reads for offline SQLite checks where supported and refuses corrupt copies", () => {
    const ps1 = readFileSync(new URL("../../../deploy/windows/update-hub.ps1", import.meta.url), "utf8");
    const backupCode = ps1.match(/\$backupScriptBody\s*=\s*@'\r?\n([\s\S]*?)\r?\n'@/)?.[1];
    const restoreCode = ps1.match(/\$verifyRestoreScript\s*=\s*@'\r?\n([\s\S]*?)\r?\n'@/)?.[1];
    assert.ok(backupCode && restoreCode);
    const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-offline-check-"));
    try {
      const file = path.join(dir, "source.sqlite");
      const snapshot = path.join(dir, "copy.sqlite");
      const script = path.join(dir, "backup.cjs");
      writeFileSync(script, backupCode);
      const run = (...args: string[]) => execFileSync(process.execPath, ["--no-warnings", ...args], {
        stdio: "pipe", encoding: "utf8",
      });
      const db = new DatabaseSync(file);
      let expected: number;
      try {
        db.exec("CREATE TABLE sample (n INTEGER CHECK (n > 0)); INSERT INTO sample VALUES (1)");
        expected = Number(db.prepare("PRAGMA mmap_size=1073741824").get()?.mmap_size ?? 0);
      } finally {
        db.close();
      }
      const copy = run(script, file, snapshot);
      const verify = run("-e", restoreCode, snapshot);
      assert.match(copy, /copy=\d+ ms, quick_check=\d+ ms/);
      assert.match(verify, /integrity_check=\d+ ms/);
      for (const log of [copy, verify]) assert.ok(log.includes(`mmap_size=${expected} B`), log);

      // Make a structurally readable database that still fails SQLite's checks.
      const damaged = new DatabaseSync(snapshot);
      try {
        damaged.exec("PRAGMA ignore_check_constraints=ON; INSERT INTO sample VALUES (0)");
      } finally {
        damaged.close();
      }
      const refused = path.join(dir, "refused.sqlite");
      assert.throws(() => run(script, snapshot, refused), /snapshot validation failed/);
      assert.equal(existsSync(refused), false);
      const staged = path.join(dir, "hub.sqlite.rollback-tmp-1");
      copyFileSync(snapshot, staged);
      assert.throws(() => run("-e", restoreCode, staged, "staged"), /integrity_check failed.*CHECK constraint failed/);
      assert.deepEqual(readFileSync(staged), readFileSync(snapshot));
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("gives only the Windows updater an hour and keeps backup and firewall tasks at 30 minutes", () => {
    const installer = readFileSync(new URL("../../../deploy/windows/install-hub.ps1", import.meta.url), "utf8");
    const lines = installer.replace(/`\r?\n\s*/g, " ").split(/\r?\n/);
    for (const [name, minutes] of [["Updater", 60], ["Backup", 30], ["WSL-Firewall", 30]] as const) {
      const registration = lines.find(line => line.startsWith(`Register-ScheduledTask -TaskName "FullMagValid-${name}"`));
      const settings = registration?.match(/-Settings (\$\w+)/)?.[1];
      assert.ok(settings, `missing settings for ${name}`);
      const declaration = lines.find(line => line.startsWith(`${settings} = New-ScheduledTaskSettingsSet `));
      assert.ok(declaration?.includes(`-ExecutionTimeLimit (New-TimeSpan -Minutes ${minutes})`), name);
    }
  });

  it("keeps Caddy outside app/ and wires the Windows Hub switch into the updater", () => {
    const hereDir = path.dirname(fileURLToPath(import.meta.url));
    const installPs1 = readFileSync(path.resolve(hereDir, "../../../deploy/windows/install-hub.ps1"), "utf8");
    const updatePs1 = readFileSync(path.resolve(hereDir, "../../../deploy/windows/update-hub.ps1"), "utf8");

    // Caddy must never use $appDir as WorkingDirectory (Windows denies Move-Item on a directory held as CWD).
    const caddyStartLine = installPs1.split(/\r?\n/).find((line) => line.includes("caddyExeEsc") && line.includes("Start-Process"));
    assert.ok(caddyStartLine, "expected Start-Process line for caddy.exe in install-hub.ps1");
    assert.match(caddyStartLine, /-WorkingDirectory\s+'\$dataRootEsc'/);
    assert.doesNotMatch(caddyStartLine, /-WorkingDirectory\s+'\$appDirEsc'/);

    // Actual swaps and failure recovery are exercised in Windows PowerShell by test-update.ps1.
    assert.match(updatePs1, /function\s+Repair-CaddyWorkingDirectory\b/);
    assert.match(updatePs1, /function\s+Invoke-DirectorySwapOpWithRetry\b/);
    assert.match(updatePs1, /Wait-Process\b/);
    assert.match(updatePs1, /run-server\.ps1/);
    assert.match(updatePs1, /Switch-HubBuild\s+-RootPath\s+\$DataRoot/);
    assert.match(updatePs1, /function\s+Resolve-HubDepsRoot\b/);
    assert.match(updatePs1, /function\s+Ensure-HubDependencies\b/);
    assert.match(updatePs1, /function\s+Invoke-HubDepsAndStagingPrune\b/);
    assert.match(updatePs1, /hub-deps-cache\.mjs/);
  });
});

import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { test, type TestContext } from "node:test";

import { SlotPoolManager } from "../../../adapters/fullmag-provisioner/slot-pool.mjs";

const sha = "a".repeat(40);
const slotId = "valid-slot-1";
const worktreeId = slotId + "-0123456789abcdef";
const project = "fullmag-worktree-" + worktreeId;

function fixture(t: TestContext, override: Record<string, unknown> = {}) {
  const root = mkdtempSync(path.join(os.tmpdir(), "fmv slot-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const mainRepo = path.join(root, "fullmag");
  const worktreePath = path.join(root, "worktrees", slotId);
  const storage = path.join(root, "storage");
  const registration = { repo_root: worktreePath, worktree_id: worktreeId,
    owner: "fullmagvalid", task_id: slotId, state: "active", ...override };
  mkdirSync(path.join(storage, "index"), { recursive: true });
  writeFileSync(path.join(storage, "index", worktreeId + ".json"), JSON.stringify(registration));
  const calls: string[][] = [];
  const pool = new SlotPoolManager({
    mainRepo, nodeId: "eos", diskProbe: async () => ({ freeBytes: 120 * 1024 ** 3, usedPct: 20 }),
    execCommand: async (bin: string, args: string[]) => {
      calls.push([bin, ...args]);
      const ok = (stdout = "") => ({ exitCode: 0, stdout, stderr: "" });
      if (bin === "git" && args.includes("rev-parse")) return ok(sha + "\n");
      if (args.includes("scripts/fullmag_storage.py")) {
        assert.equal(args[args.indexOf("--repo-root") + 1], worktreePath);
        const resolved = { storage_root: storage, repo_root: worktreePath, worktree_id: worktreeId };
        return ok(JSON.stringify(args.includes("register") ? registration : resolved));
      }
      if (bin === "docker" && args[0] === "exec") {
        if (args[1] === project + "-backend-1") return ok(sha);
        return { exitCode: 1, stdout: "", stderr: "No such container" };
      }
      return ok();
    },
  });
  return { pool, worktreePath, calls };
}

test("pinned FDM GPU uses the registered Compose project and the same SHA for a warm CPU run", async (t) => {
  const { pool, calls } = fixture(t);
  const first = await pool.acquireSlot({ attemptId: "gpu", commitSha: sha, needsUi: false, gpuAccess: "required" });
  assert.equal(first.composeProject, project);
  assert.equal(first.backendApiUrl, "http://" + project + "-backend-1:8081");
  const up = calls.find(c => c.includes("scripts/docker_dev.py"));
  assert.ok(up?.includes("--headless"));
  assert.equal(up?.[up.indexOf("--gpu-access") + 1], "required");
  await pool.releaseSlot({ slotId, attemptId: "gpu" });
  const second = await pool.acquireSlot({ attemptId: "cpu", commitSha: sha, needsUi: false });
  assert.equal(second.reusedWarmSlot, true);
  assert.equal(second.composeProject, project);
  assert.equal(calls.filter(c => c.includes("scripts/docker_dev.py")).length, 1);
});

test("restarting the provisioner resolves the registered slot before looking for active runs", async (t) => {
  const { pool, worktreePath, calls } = fixture(t);
  mkdirSync(worktreePath, { recursive: true });
  await pool.reconcileOnStartup({
    getActiveAttempts: ({ composeProject }: { composeProject: string }) =>
      composeProject === project ? ["in-progress"] : [],
  });
  assert.equal(pool.getSlot(slotId)?.leased_attempt_id, "in-progress");
  assert.equal(pool.getSlot(slotId)?.compose_project, project);
  assert.equal(calls.some(c => c.includes("close")), false);
});

test("a transient readiness failure cannot evict a slot with an active attachment", async (t) => {
  const { pool, worktreePath, calls } = fixture(t);
  mkdirSync(worktreePath, { recursive: true });
  pool.checkReadiness = async () => { throw new Error("backend busy"); };
  await pool.reconcileOnStartup({ getActiveAttempts: () => ["in-progress"] });
  assert.equal(pool.getSlot(slotId)?.state, "quarantined_blocked");
  assert.equal(pool.getSlot(slotId)?.leased_attempt_id, "in-progress");
  assert.equal(calls.some(c => c.includes("close")), false);
});

test("foreign, malformed and cross-slot storage identities never reach the launcher", async (t) => {
  for (const patch of [
    { owner: "different" }, { task_id: "valid-slot-2" }, { repo_root: "/other" },
    { worktree_id: "valid-slot-2-0000000000000000" }, { worktree_id: slotId }, { worktree_id: null },
  ]) {
    const { pool, calls } = fixture(t, patch);
    await assert.rejects(() => pool.acquireSlot({ attemptId: "bad", commitSha: sha, needsUi: false }),
      /INVALID_SLOT_IDENTITY/);
    assert.ok(!calls.some(c => c.includes("scripts/docker_dev.py") || c.includes("close")));
    assert.equal(pool.getSlot(slotId)?.state, "quarantined_blocked");
  }
});

test("a failed identity lookup on restart preserves the existing checkout for review", async (t) => {
  const { pool, calls, worktreePath } = fixture(t, { worktree_id: "" });
  mkdirSync(worktreePath, { recursive: true });
  await pool.reconcileOnStartup();
  assert.equal(pool.getSlot(slotId)?.state, "quarantined_blocked");
  assert.ok(!calls.some(c => c.includes("close") || c.includes("remove") || c.includes("exec")));
});

import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { test, type TestContext } from "node:test";

import { SlotPoolManager } from "../../../adapters/fullmag-provisioner/slot-pool.mjs";
import { RefcountedNetworkRegistry } from "../../../adapters/fullmag-provisioner/network-attachments.mjs";
import { executeBuildUpOrExecJob } from "../../../adapters/fullmag-provisioner/server.mjs";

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

function handoff(t: TestContext, rejectAt: "heartbeat" | "complete" | "after-accept" | "lost-reply", peer = false) {
  const { pool, worktreePath } = fixture(t);
  const attempt = "att_late";
  const worker = "runner-solver-1";
  const network = project + "_fullmag";
  const events: string[] = [];
  const attemptToSlot = new Map<string, string>();
  const networkRegistry = new RefcountedNetworkRegistry({
    stateFile: path.join(path.dirname(path.dirname(worktreePath)), "networks.json"),
    dockerExec: async (args: string[]) => {
      events.push(args[1]!);
      return { exitCode: 0, stdout: "", stderr: "" };
    },
  });
  const start = () => executeBuildUpOrExecJob({
    job_id: "prov_late", attempt_id: attempt, claimed_by: "prov-eos",
    payload: { mode: "reuse_or_build", worker_id: worker, target_commit: sha, needs_frontend: false },
  }, {
    slotPool: pool, networkRegistry, attemptToSlot, jobHeartbeatMs: 60_000, runnerSolverContainer: worker,
    execCmd: async (_bin: string, args: string[]) => {
      const stdout = args[0] === "ps"
        ? [project + "-backend-1", "Up (healthy)", "", project, network].join("\t")
        : "";
      if (args[0] === "exec") events.push(args.slice(2).join(" "));
      return { exitCode: 0, stdout, stderr: "" };
    },
    portalRequest: async (route: string, body: { status?: string; lease_ttl_s?: number }) => {
      const action = route.split("/").at(-1)!;
      if (action === "heartbeat") assert.equal(body.lease_ttl_s, 1800);
      if (action !== "logs") events.push(body.status ?? action);
      if (rejectAt === "lost-reply" && action === "complete") throw new Error("Connection reset");
      if (action === rejectAt) {
        if (peer) await networkRegistry.attach(worker, network, "att_other");
        return { status: 409, data: { error: "Expired job" } };
      }
      return { status: 200, data: { ok: true } };
    },
    onBuildSettled: async () => {
      events.push("settled");
      if (rejectAt === "after-accept") throw new Error("Heartbeat unavailable after acceptance");
    },
  });
  const refs = () => networkRegistry.getActiveAttempts(worker, network);
  return { start, events, refs, pool, attemptToSlot };
}

test("startup preserves network owners when Docker cannot establish membership", async (t) => {
  const { worktreePath } = fixture(t);
  const stateFile = path.join(path.dirname(path.dirname(worktreePath)), "attachments.json");
  const runner = "runner-solver-1", network = project + "_fullmag";
  let reply = { exitCode: 0, stdout: "", stderr: "" };
  const registry = () => new RefcountedNetworkRegistry({ stateFile, dockerExec: async () => reply });
  const first = registry();
  await first.attach(runner, network, "att_still_active");
  const before = readFileSync(stateFile);
  for (const result of [
    { exitCode: 124, stdout: "", stderr: "timeout" },
    { exitCode: 1, stdout: "", stderr: "Cannot connect to Docker" },
    ...["not-json", "[]", "[{}]", '[{"Containers":null}]', '[{"Containers":{"id":{}}}]',
      '[{"Name":"other","Containers":{}}]'].map(stdout => ({ exitCode: 0, stdout, stderr: "" })),
  ]) {
    reply = result;
    const restarted = registry();
    await restarted.reconcileOnStartup();
    assert.deepEqual(restarted.getActiveAttempts(runner, network), ["att_still_active"]);
    assert.deepEqual(readFileSync(stateFile), before);
  }
  reply = { exitCode: 0, stdout: JSON.stringify([{ Name: network, Containers: {} }]), stderr: "" };
  await registry().reconcileOnStartup();
  assert.deepEqual(registry().getActiveAttempts(runner, network), []);
  await registry().attach(runner, network, "att_other");
  reply = { exitCode: 1, stdout: "", stderr: "Error: No such network: " + network };
  await registry().reconcileOnStartup();
  assert.deepEqual(registry().getActiveAttempts(runner, network), []);
});

test("a lease rejected after building never attaches the runner or creates an execution directory", async (t) => {
  const ctx = handoff(t, "heartbeat");
  await assert.rejects(ctx.start(), /409/);
  assert.deepEqual(ctx.events, ["heartbeat"]);
  assert.deepEqual(ctx.refs(), []);
  assert.equal(ctx.attemptToSlot.size, 0);
  assert.equal(ctx.pool.getSlot(slotId)?.state, "warm_idle");
});

test("a rejected completion removes only the unaccepted checkout and its attachment", async (t) => {
  for (const peer of [false, true]) {
    const ctx = handoff(t, "complete", peer);
    await assert.rejects(ctx.start(), /409/);
    assert.ok(ctx.events.includes("connect"));
    assert.ok(ctx.events.includes("rm -rf /tmp/testlab-ephemeral-att_late"));
    assert.equal(ctx.events.includes("disconnect"), !peer);
    assert.ok(!ctx.events.includes("settled") && !ctx.events.includes("failed"));
    assert.deepEqual(ctx.refs(), peer ? ["att_other"] : []);
    assert.equal(ctx.attemptToSlot.size, 0);
    assert.equal(ctx.pool.getSlot(slotId)?.state, peer ? "leased" : "warm_idle");
  }
});

test("an ambiguous reply preserves the lease for normal cleanup or reconciliation", async (t) => {
  const ctx = handoff(t, "lost-reply");
  await assert.rejects(ctx.start(), { code: "CHECKOUT_HANDOFF_UNKNOWN" });
  assert.equal(ctx.pool.getSlot(slotId)?.state, "leased");
  assert.equal(ctx.attemptToSlot.get("att_late"), slotId);
  assert.deepEqual(ctx.refs(), ["att_late"]);
  assert.ok(!ctx.events.includes("failed") && !ctx.events.includes("settled"));
  assert.ok(!ctx.events.some(event => event.startsWith("rm ")));
});

test("a failed inventory refresh cannot roll back a checkout accepted by the Hub", async (t) => {
  const ctx = handoff(t, "after-accept");
  const result = await ctx.start();
  assert.equal(result.slot_id, slotId);
  assert.ok(ctx.events.includes("ready") && ctx.events.includes("settled"));
  assert.ok(!ctx.events.includes("failed"));
  assert.deepEqual(ctx.refs(), ["att_late"]);
  assert.equal(ctx.attemptToSlot.get("att_late"), slotId);
  assert.equal(ctx.pool.getSlot(slotId)?.state, "leased");
});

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

test("default frontend readiness probe uses non-redirecting HTTPConnection so cold Next.js redirects do not time out", async (t) => {
  const { pool, calls } = fixture(t);
  const origExec = pool.execCommand;
  pool.execCommand = async (bin: string, args: string[], opts?: { cwd?: string; timeoutMs?: number }) => {
    if (bin === "docker" && args[0] === "exec" && args[1] === project + "-frontend-1") {
      calls.push([bin, ...args]);
      return { exitCode: 0, stdout: "307\n", stderr: "" };
    }
    return origExec(bin, args, opts);
  };
  const lease = await pool.acquireSlot({ attemptId: "ui-1", commitSha: sha, needsUi: true });
  assert.equal(lease.frontendUrl, "http://" + project + "-frontend-1:8080");
  const feProbe = calls.find(c => c[0] === "docker" && c[1] === "exec" && c[2] === project + "-frontend-1");
  assert.ok(feProbe, "Expected frontend readiness docker exec probe");
  const script = feProbe[feProbe.length - 1] ?? "";
  assert.ok(
    script.includes("http.client.HTTPConnection") && !script.includes("urllib.request.urlopen"),
    `Expected non-redirecting HTTPConnection probe, got: ${script}`,
  );
});

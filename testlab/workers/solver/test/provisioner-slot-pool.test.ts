import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { EventEmitter } from "node:events";
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import type { AddressInfo } from "node:net";
import os from "node:os";
import path from "node:path";
import { describe, it } from "node:test";
import { pathToFileURL } from "node:url";

import type { ProvisionSlotRecord, ProvisionSlotState } from "@testlab/contracts";
import { createPortalServer, dispatchFastRpcToProvisioner } from "@testlab/api";
import { TestLabStore } from "@testlab/orchestration";
import { RefcountedNetworkRegistry } from "../../../adapters/fullmag-provisioner/network-attachments.mjs";
import {
  confirmSolverResult,
  createPortalClient,
  createProvisionerDispatcher,
  resetSlotBackendSessions,
  resolveSlotIdleTtlMs,
  runConcurrentProvisionerLoops,
} from "../../../adapters/fullmag-provisioner/server.mjs";
import {
  DEFAULT_IDLE_TTL_MS,
  SlotPoolManager,
  defaultDiskProbe,
  defaultExecCommand,
  parseDfPkOutput,
  sanitizeBuildLogLine,
  startSlotContainerLogTailer,
} from "../../../adapters/fullmag-provisioner/slot-pool.mjs";

const slotDigest = "1234567890abcdef";
const slotProject = (n: number) => "fullmag-worktree-valid-slot-" + n + "-" + slotDigest;

function storageReply(args: string[]) {
  if (!args.includes("scripts/fullmag_storage.py")) return "";
  const repo = args[args.indexOf("--repo-root") + 1]!;
  const slot = path.basename(repo);
  const identity = { repo_root: repo, worktree_id: slot + "-" + slotDigest };
  const record = { ...identity, owner: "fullmagvalid", task_id: slot, state: "active" };
  if (args.includes("register")) return JSON.stringify(record);
  const storage = path.join(path.dirname(path.dirname(repo)), "storage");
  mkdirSync(path.join(storage, "index"), { recursive: true });
  writeFileSync(path.join(storage, "index", identity.worktree_id + ".json"), JSON.stringify(record));
  return JSON.stringify({ ...identity, storage_root: storage });
}

const EXPECTED_SLOT_RECORD_KEYS = [
  "block_reason",
  "compose_project",
  "current_commit_sha",
  "free_disk_bytes",
  "frontend_ready",
  "leased_attempt_id",
  "leased_recorder_session_id",
  "node_id",
  "slot_id",
  "state",
  "updated_at",
];

describe("SlotPoolManager valid-slot-1..K lifecycle, frozen CLI flags, PROMOTING_FRONTEND & disk guard", () => {
  it("registers slots via fullmag_storage.py, promotes headless WARM_IDLE to frontend_ready=1 for UI runs, evicts via worktree_lifecycle.py close --allow-unmerged without --force, and aborts on <20 GiB disk pressure", async () => {
    const root = mkdtempSync(path.join(os.tmpdir(), "fmv-slot-pool-"));
    const mainRepo = path.join(root, "fullmag");
    const commands: string[][] = [];
    let freeBytes = 50 * 1024 ** 3; // 50 GiB
    let usedPct = 60;

    const pool = new SlotPoolManager({
      mainRepo,
      projectRoot: root,
      nodeId: "eos",
      maxSlots: 2,
      diskProbe: async () => ({ freeBytes, usedPct }),
      execCommand: async (bin: string, args: string[]) => {
        commands.push([bin, ...args]);
        return { exitCode: 0, stdout: storageReply(args), stderr: "" };
      },
      checkReadiness: async ({ commitSha, needsUi }: { commitSha: string; needsUi: boolean }) => ({
        cleanGit: true,
        backendCommitSha: commitSha,
        frontendHttpOk: needsUi,
      }),
    });

    try {
      const sha1 = "1".repeat(40);
      const sha2 = "2".repeat(40);
      const sha3 = "3".repeat(40);

      // 1. Headless acquire on valid-slot-1 -> git worktree add --detach, fullmag_storage.py register, docker_dev.py up --headless
      const lease1 = await pool.acquireSlot({ attemptId: "att-1", commitSha: sha1, needsUi: false });
      assert.equal(lease1.slotId, "valid-slot-1");
      assert.equal(lease1.reusedWarmSlot, false);
      assert.equal(lease1.promotedFrontend, false);
      assert.equal(lease1.composeProject, slotProject(1));
      assert.equal(lease1.worktreePath, path.join(root, "worktrees", "valid-slot-1"));
      assert.equal(lease1.frontendUrl, null);
      assert.ok(
        commands.some(
          (c) =>
            c.includes("scripts/fullmag_storage.py") &&
            c.includes("register") &&
            c.includes("--task-id") &&
            c.includes("valid-slot-1") &&
            c.includes("--owner") &&
            c.includes("fullmagvalid"),
        ),
      );
      assert.ok(commands.some((c) => c.includes("scripts/docker_dev.py") && c.includes("--headless")));

      await pool.releaseSlot({ slotId: "valid-slot-1", attemptId: "att-1" });

      // 2. Review Focus #1: Same SHA requested with needsUi=true MUST promote frontend (run docker_dev.py up WITHOUT --headless)
      const cmdCountBeforeUi = commands.length;
      const leaseUi = await pool.acquireSlot({ attemptId: "att-2", commitSha: sha1, needsUi: true });
      assert.equal(leaseUi.slotId, "valid-slot-1");
      assert.equal(leaseUi.promotedFrontend, true);
      assert.ok(leaseUi.frontendUrl?.includes(":8080"));
      const uiCmds = commands.slice(cmdCountBeforeUi);
      assert.ok(
        uiCmds.some((c) => c.includes("scripts/docker_dev.py") && c.includes("up") && !c.includes("--headless")),
        "Expected docker_dev.py up without --headless during PROMOTING_FRONTEND",
      );
      await pool.releaseSlot({ slotId: "valid-slot-1", attemptId: "att-2" });

      // Subsequent UI run on same SHA reuses WARM_IDLE directly without re-running docker_dev.py up
      const cmdCountBeforeWarmUiReuse = commands.length;
      const leaseUiWarm = await pool.acquireSlot({ attemptId: "att-2b", commitSha: sha1, needsUi: true });
      assert.equal(leaseUiWarm.slotId, "valid-slot-1");
      assert.equal(leaseUiWarm.reusedWarmSlot, true);
      assert.equal(leaseUiWarm.promotedFrontend, false);
      assert.equal(
        commands.slice(cmdCountBeforeWarmUiReuse).some((c) => c.includes("scripts/docker_dev.py")),
        false,
      );
      await pool.releaseSlot({ slotId: "valid-slot-1", attemptId: "att-2b" });

      // 3. Fill slot 2 with sha2, release, then request sha3 -> LRU WARM_IDLE slot evicted via worktree_lifecycle.py close --remove-worktree --allow-unmerged (NEVER --force!)
      const leaseS2 = await pool.acquireSlot({ attemptId: "att-3", commitSha: sha2, needsUi: false });
      assert.equal(leaseS2.slotId, "valid-slot-2");
      await pool.releaseSlot({ slotId: "valid-slot-2", attemptId: "att-3" });

      await pool.acquireSlot({ attemptId: "att-4", commitSha: sha3, needsUi: false });
      assert.ok(
        commands.some(
          (c) =>
            c.includes("scripts/worktree_lifecycle.py") &&
            c.includes("close") &&
            c.includes("--remove-worktree") &&
            c.includes("--allow-unmerged"),
        ),
      );
      assert.equal(
        commands.some((c) => c.includes("--force") || c.includes("--remove-retired-control-volume")),
        false,
        "git worktree remove --force is strictly forbidden",
      );
      await pool.releaseSlot({ slotId: "valid-slot-1", attemptId: "att-4" });

      // Pressure must not evict healthy slots, including on an explicit rebuild.
      const beforePressure = commands.length;
      freeBytes = 12 * 1024 ** 3;
      await assert.rejects(
        () => pool.acquireSlot({ attemptId: "att-low-disk", commitSha: "4".repeat(40), needsUi: false }),
        /DISK_PRESSURE_ABORT/,
      );
      await assert.rejects(
        () => pool.acquireSlot({ attemptId: "att-rebuild", commitSha: sha3, needsUi: false, forceRebuild: true }),
        /DISK_PRESSURE_ABORT/,
      );
      assert.deepEqual(commands.slice(beforePressure), []);
      for (const slot of pool.listSlots()) assert.equal(slot.state, "warm_idle");
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });

  it("emits ProvisionSlotRecord objects matching @testlab/contracts 1:1 and persists into TestLabStore.upsertProvisionSlot", async () => {
    const root = mkdtempSync(path.join(os.tmpdir(), "fmv-slot-contract-"));
    const mainRepo = path.join(root, "fullmag");
    const storeDir = path.join(root, "hub-store");
    const store = new TestLabStore({
      dbPath: ":memory:",
      artifactsDir: path.join(storeDir, "artifacts"),
    });

    const minClamped = new SlotPoolManager({ mainRepo, projectRoot: root, nodeId: "eos", maxSlots: 1 });
    const maxClamped = new SlotPoolManager({ mainRepo, projectRoot: root, nodeId: "eos", maxSlots: 99 });
    assert.equal(minClamped.listSlots().length, 2);
    assert.equal(maxClamped.listSlots().length, 6);
    assert.equal(maxClamped.listSlots()[5]?.slot_id, "valid-slot-6");
    assert.equal(maxClamped.listSlots()[5]?.compose_project, "fullmag-worktree-valid-slot-6");

    const observed: ProvisionSlotRecord[] = [];
    const pool = new SlotPoolManager({
      mainRepo,
      projectRoot: root,
      nodeId: "eos",
      maxSlots: 2,
      diskProbe: async () => ({ freeBytes: 80 * 1024 ** 3, usedPct: 45 }),
      execCommand: async (_bin: string, args: string[]) => ({ exitCode: 0, stdout: storageReply(args), stderr: "" }),
      checkReadiness: async ({ commitSha, needsUi }: { commitSha: string; needsUi: boolean }) => ({
        cleanGit: true,
        backendCommitSha: commitSha,
        frontendHttpOk: needsUi,
      }),
      onSlotChange: async (slot: ProvisionSlotRecord) => {
        assert.deepEqual(Object.keys(slot).sort(), EXPECTED_SLOT_RECORD_KEYS);
        assert.equal(typeof slot.frontend_ready, "boolean");
        observed.push(slot);
        store.upsertProvisionSlot(slot);
      },
    });

    try {
      const shaA = "a".repeat(40);
      await pool.acquireSlot({ attemptId: "att-a1", commitSha: shaA, needsUi: false });
      const releasedHeadless = await pool.releaseSlot({ slotId: "valid-slot-1", attemptId: "att-a1" });
      assert.equal(releasedHeadless.state, "warm_idle");
      assert.equal(releasedHeadless.frontend_ready, false);

      await pool.acquireSlot({ attemptId: "att-a2", commitSha: shaA, needsUi: true });
      const leasedUi = pool.listSlots().find((s: ProvisionSlotRecord) => s.slot_id === "valid-slot-1");
      assert.ok(leasedUi);
      assert.equal(leasedUi.state, "leased");
      assert.equal(leasedUi.frontend_ready, true);
      assert.equal(leasedUi.leased_attempt_id, "att-a2");

      await pool.releaseSlot({ slotId: "valid-slot-1", attemptId: "att-a2" });
      const evicted = await pool.evictSlot("valid-slot-1", "manual_operator_evict");
      assert.equal(evicted.state, "empty");
      assert.equal(evicted.current_commit_sha, null);
      assert.equal(evicted.frontend_ready, false);

      const statesForSlot1: ProvisionSlotState[] = observed
        .filter((s) => s.slot_id === "valid-slot-1")
        .map((s) => s.state);
      assert.deepEqual(statesForSlot1, [
        "preparing",
        "leased",
        "resetting",
        "warm_idle",
        "promoting_frontend",
        "leased",
        "resetting",
        "warm_idle",
        "evicting",
        "empty",
      ]);

      const stored = store.listProvisionSlots("eos");
      assert.equal(stored.length, 1);
      assert.equal(stored[0]?.slot_id, "valid-slot-1");
      assert.equal(stored[0]?.state, "empty");
    } finally {
      store.close();
      rmSync(root, { recursive: true, force: true });
    }
  });

  it("quarantines slot as quarantined_blocked with block_reason when worktree_lifecycle.py close fails without --force and falls back to healthy slot", async () => {
    const root = mkdtempSync(path.join(os.tmpdir(), "fmv-slot-quarantine-"));
    const mainRepo = path.join(root, "fullmag");
    const commands: string[][] = [];

    const pool = new SlotPoolManager({
      mainRepo,
      projectRoot: root,
      nodeId: "eos",
      maxSlots: 2,
      diskProbe: async () => ({ freeBytes: 60 * 1024 ** 3, usedPct: 50 }),
      execCommand: async (bin: string, args: string[]) => {
        commands.push([bin, ...args]);
        if (args.includes("scripts/worktree_lifecycle.py") && args.includes("close") && args.includes("valid-slot-1")) {
          return {
            exitCode: 2,
            stdout: "",
            stderr: "[fullmag worktree-lifecycle] Refusing to remove dirty worktree valid-slot-1",
          };
        }
        return { exitCode: 0, stdout: storageReply(args), stderr: "" };
      },
      checkReadiness: async ({ commitSha, needsUi }: { commitSha: string; needsUi: boolean }) => ({
        cleanGit: true,
        backendCommitSha: commitSha,
        frontendHttpOk: needsUi,
      }),
    });

    try {
      const sha1 = "b".repeat(40);
      const sha2 = "c".repeat(40);
      const sha3 = "d".repeat(40);

      await pool.acquireSlot({ attemptId: "att-q1", commitSha: sha1, needsUi: false });
      await pool.releaseSlot({ slotId: "valid-slot-1", attemptId: "att-q1" });

      await pool.acquireSlot({ attemptId: "att-q2", commitSha: sha2, needsUi: false });
      await pool.releaseSlot({ slotId: "valid-slot-2", attemptId: "att-q2" });

      // Acquiring sha3 tries to evict LRU valid-slot-1 -> close exits 2 -> valid-slot-1 quarantined_blocked, falls back to valid-slot-2!
      const fallbackLease = await pool.acquireSlot({ attemptId: "att-q3", commitSha: sha3, needsUi: false });
      assert.equal(fallbackLease.slotId, "valid-slot-2");

      const slots = pool.listSlots();
      const s1 = slots.find((s: ProvisionSlotRecord) => s.slot_id === "valid-slot-1");
      assert.ok(s1);
      assert.equal(s1.state, "quarantined_blocked");
      assert.match(s1.block_reason ?? "", /Refusing to remove dirty worktree valid-slot-1/);
      assert.equal(commands.some((c) => c.includes("--force")), false);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });

  it("evicts dirty or forceEvict slots during releaseSlot and waits for new capacity without self-eviction", async () => {
    const root = mkdtempSync(path.join(os.tmpdir(), "fmv-slot-reset-evict-"));
    const mainRepo = path.join(root, "fullmag");
    const commands: string[][] = [];
    let cleanGit = true;
    let freeBytes = 40 * 1024 ** 3;
    let usedPct = 55;

    const pool = new SlotPoolManager({
      mainRepo,
      projectRoot: root,
      nodeId: "eos",
      maxSlots: 2,
      diskProbe: async () => ({ freeBytes, usedPct }),
      execCommand: async (bin: string, args: string[]) => {
        commands.push([bin, ...args]);
        return { exitCode: 0, stdout: storageReply(args), stderr: "" };
      },
      checkReadiness: async ({ commitSha, needsUi }: { commitSha: string; needsUi: boolean }) => ({
        cleanGit,
        backendCommitSha: commitSha,
        frontendHttpOk: needsUi,
      }),
    });

    try {
      const sha1 = "e".repeat(40);
      const sha2 = "f".repeat(40);

      await pool.acquireSlot({ attemptId: "att-r1", commitSha: sha1, needsUi: false });
      // Dirty git tree on release -> RESETTING -> EVICTING -> EMPTY
      cleanGit = false;
      const dirtyReleased = await pool.releaseSlot({ slotId: "valid-slot-1", attemptId: "att-r1" });
      assert.equal(dirtyReleased.state, "empty");

      cleanGit = true;
      await pool.acquireSlot({ attemptId: "att-r2", commitSha: sha1, needsUi: false });
      await pool.releaseSlot({ slotId: "valid-slot-1", attemptId: "att-r2" });
      assert.equal(pool.listSlots()[0]?.state, "warm_idle");

      usedPct = 92;
      await assert.rejects(
        () => pool.acquireSlot({ attemptId: "att-pressure", commitSha: sha2, needsUi: false }),
        /DISK_PRESSURE_ABORT/,
      );
      const reused = await pool.acquireSlot({ attemptId: "att-reuse", commitSha: sha1, needsUi: false });
      const released = await pool.releaseSlot({ slotId: reused.slotId, attemptId: "att-reuse" });
      assert.equal(released.state, "warm_idle");
      assert.equal(commands.some((args) => args.includes("trim-cache")), false);
      usedPct = 70;
      freeBytes = 35 * 1024 ** 3;
      const recovered = await pool.acquireSlot({ attemptId: "att-r3", commitSha: sha2, needsUi: false });
      assert.equal(recovered.slotId, "valid-slot-2");
      const forceReleased = await pool.releaseSlot({
        slotId: recovered.slotId,
        attemptId: "att-r3",
        forceEvict: true,
      });
      assert.equal(forceReleased.state, "empty");
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });

  it("blocks a new build on an unknown probe before touching slots or another project's resources", async () => {
    const calls: string[][] = [];
    const pool = new SlotPoolManager({
      mainRepo: "/repo/fullmag", nodeId: "eos", maxSlots: 1,
      diskProbe: async () => ({ freeBytes: Number.NaN, usedPct: 2 }),
      execCommand: async (bin: string, args: string[]) => {
        calls.push([bin, ...args]);
        return { exitCode: 1, stdout: "", stderr: "engine unavailable" };
      },
    });
    await assert.rejects(
      () => pool.acquireSlot({ attemptId: "att-unknown", commitSha: "a".repeat(40), needsUi: false }),
      /DISK_PROBE/,
    );
    assert.deepEqual(calls, []);
    assert.equal(pool.listSlots()[0]?.state, "empty");
  });

  it("rejects BINARY_COMMIT_MISMATCH fail-closed, guards releaseSlot lease ownership, and parses POSIX df -Pk output", async () => {
    const parsedSingle = parseDfPkOutput(
      [
        "Filesystem     1024-blocks      Used Available Capacity Mounted on",
        "/dev/sdc        1055762868 422305148 579770628      43% /",
      ].join("\n"),
    );
    assert.equal(parsedSingle.freeBytes, 579770628 * 1024);
    assert.equal(parsedSingle.usedPct, 43);

    const parsedWrapped = parseDfPkOutput(
      [
        "Filesystem     1024-blocks      Used Available Capacity Mounted on",
        "/dev/mapper/very-long-logical-volume-name",
        "                 209715200 188743680  20971520      91% /home/work",
      ].join("\n"),
    );
    assert.equal(parsedWrapped.freeBytes, 20971520 * 1024);
    assert.equal(parsedWrapped.usedPct, 91);

    const root = mkdtempSync(path.join(os.tmpdir(), "fmv-slot-mismatch-"));
    const mainRepo = path.join(root, "fullmag");
    let reportedSha = "9".repeat(40);

    const pool = new SlotPoolManager({
      mainRepo,
      projectRoot: root,
      nodeId: "eos",
      maxSlots: 2,
      diskProbe: async () => ({ freeBytes: 50 * 1024 ** 3, usedPct: 50 }),
      execCommand: async (_bin: string, args: string[]) => ({ exitCode: 0, stdout: storageReply(args), stderr: "" }),
      checkReadiness: async ({ needsUi }: { needsUi: boolean }) => ({
        cleanGit: true,
        backendCommitSha: reportedSha,
        frontendHttpOk: needsUi,
      }),
    });

    try {
      await assert.rejects(
        () => pool.acquireSlot({ attemptId: "att-mis", commitSha: "8".repeat(40), needsUi: false }),
        /BINARY_COMMIT_MISMATCH/,
      );
      // Failed preparing slot was cleaned up back to empty, not leaked
      assert.equal(pool.listSlots()[0]?.state, "empty");

      reportedSha = "8".repeat(40);
      await pool.acquireSlot({ attemptId: "att-owner", commitSha: reportedSha, needsUi: false });
      await assert.rejects(
        () => pool.releaseSlot({ slotId: "valid-slot-1", attemptId: "att-impostor" }),
        /SLOT_LEASE_MISMATCH/,
      );
      await pool.releaseSlot({ slotId: "valid-slot-1", attemptId: "att-owner" });
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });

  it("allocates distinct slots under concurrent acquireSlot calls, reaps expired idle slots, and probes live disk via df -Pk", async () => {
    const root = mkdtempSync(path.join(os.tmpdir(), "fmv-slot-concurrent-"));
    const mainRepo = path.join(root, "fullmag");
    let clockMs = 1_700_000_000_000;

    const liveDisk = await defaultDiskProbe(root);
    assert.ok(liveDisk.freeBytes > 0);
    assert.ok(liveDisk.usedPct >= 0 && liveDisk.usedPct <= 100);

    const pool = new SlotPoolManager({
      mainRepo,
      projectRoot: root,
      nodeId: "eos",
      maxSlots: 2,
      idleTtlMs: 45 * 60 * 1000,
      now: () => clockMs,
      diskProbe: async () => ({ freeBytes: 80 * 1024 ** 3, usedPct: 40 }),
      execCommand: async (_bin: string, args: string[]) => {
        await new Promise((r) => setTimeout(r, 5));
        assert.ok(!args.includes("--remove-retired-control-volume") && !args.includes("trim-cache"));
        return { exitCode: 0, stdout: storageReply(args), stderr: "" };
      },
      checkReadiness: async ({ commitSha, needsUi }: { commitSha: string; needsUi: boolean }) => ({
        cleanGit: true,
        backendCommitSha: commitSha,
        frontendHttpOk: needsUi,
      }),
    });

    try {
      const [leaseA, leaseB] = await Promise.all([
        pool.acquireSlot({ attemptId: "att-c1", commitSha: "a".repeat(40), needsUi: false }),
        pool.acquireSlot({ attemptId: "att-c2", commitSha: "b".repeat(40), needsUi: false }),
      ]);
      assert.notEqual(leaseA.slotId, leaseB.slotId);
      assert.deepEqual([leaseA.slotId, leaseB.slotId].sort(), ["valid-slot-1", "valid-slot-2"]);

      // Pool full while both leased -> NO_AVAILABLE_PROVISION_SLOT
      await assert.rejects(
        () => pool.acquireSlot({ attemptId: "att-c3", commitSha: "c".repeat(40), needsUi: false }),
        /NO_AVAILABLE_PROVISION_SLOT/,
      );

      await pool.releaseSlot({ slotId: leaseA.slotId, attemptId: "att-c1" });
      clockMs += 10 * 60 * 1000; // +10m
      await pool.releaseSlot({ slotId: leaseB.slotId, attemptId: "att-c2" });

      // Advance +36m: leaseA has been idle 46m (>= 45m TTL), leaseB only 36m (< 45m TTL)
      clockMs += 36 * 60 * 1000;
      const reaped = await pool.reapExpiredIdleSlots();
      assert.equal(reaped.length, 1);
      assert.equal(reaped[0]?.slot_id, leaseA.slotId);
      assert.equal(reaped[0]?.state, "empty");
      assert.equal(pool.getSlot(leaseB.slotId)?.state, "warm_idle");
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });
});

describe("RefcountedNetworkRegistry Multi-GPU isolation & non-blocking cleanup lane", () => {
  it("never disconnects sibling Multi-GPU attempt (even across provisioner restart) and completes cleanup while build_up is running", async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-net-ref-"));
    const stateFile = path.join(dir, "network-attachments.json");
    const dockerCalls: string[][] = [];
    let containerAttachedInDocker = false;

    const dockerExec = async (args: string[]) => {
      dockerCalls.push(args);
      if (args[0] === "network" && args[1] === "connect") containerAttachedInDocker = true;
      if (args[0] === "network" && args[1] === "disconnect") containerAttachedInDocker = false;
      if (args[0] === "network" && args[1] === "inspect") {
        return {
          exitCode: 0,
          stdout: JSON.stringify([
            {
              Containers: containerAttachedInDocker
                ? { c1: { Name: "fullmagvalid-remote-runner-runner-solver-1" } }
                : {},
            },
          ]),
          stderr: "",
        };
      }
      return { exitCode: 0, stdout: "", stderr: "" };
    };

    try {
      const reg1 = new RefcountedNetworkRegistry({ stateFile, dockerExec });
      const net = "fullmag-worktree-valid-slot-1_default";
      const ctr = "fullmagvalid-remote-runner-runner-solver-1";

      await reg1.attach(ctr, net, "att-gpu0");
      await reg1.attach(ctr, net, "att-gpu1");
      assert.equal(dockerCalls.filter((c) => c[1] === "connect").length, 1);

      // Review Focus #4: Simulate provisioner process restart mid-flight with both GPU attempts active
      const regAfterRestart = new RefcountedNetworkRegistry({ stateFile, dockerExec });
      await regAfterRestart.reconcileOnStartup();

      const d1 = await regAfterRestart.detach(ctr, net, "att-gpu0");
      assert.equal(d1.disconnectedNow, false);
      assert.equal(d1.activeCount, 1);
      assert.equal(dockerCalls.filter((c) => c[1] === "disconnect").length, 0);

      const d2 = await regAfterRestart.detach(ctr, net, "att-gpu1");
      assert.equal(d2.disconnectedNow, true);
      assert.equal(d2.activeCount, 0);
      assert.equal(dockerCalls.filter((c) => c[1] === "disconnect").length, 1);

      // Verify cleanup lane finishes in <200ms while build_up job is blocked for 2000ms
      let buildFinished = false;
      let cleanupFinishedWhileBuildRunning = false;
      const dispatcher = createProvisionerDispatcher({
        fastRpcConcurrency: 2,
        cleanupConcurrency: 2,
        buildConcurrency: 2,
        handlers: {
          build_up: async () => {
            await new Promise((r) => setTimeout(r, 600));
            buildFinished = true;
            return { ok: true };
          },
          cleanup: async () => {
            cleanupFinishedWhileBuildRunning = !buildFinished;
            return { cleaned: true };
          },
          reconcile: async () => ({ reconciled: true }),
          fast_rpc: async () => ({ files: ["crates/fullmag-fem/src/lib.rs"] }),
        },
      });
      await Promise.all([
        dispatcher.dispatch({ job_id: "j-build", lane: "build_up" }),
        new Promise((r) => setTimeout(r, 40)).then(() =>
          dispatcher.dispatch({ job_id: "j-clean", lane: "cleanup" }),
        ),
      ]);
      assert.equal(cleanupFinishedWhileBuildRunning, true);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("serializes concurrent attach/detach per (container, network) pair and prunes stale entries when Docker container was disconnected offline", async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-net-conc-"));
    const stateFile = path.join(dir, "network-attachments.json");
    let connectCalls = 0;
    let disconnectCalls = 0;
    let liveAttached = false;

    const dockerExec = async (args: string[]) => {
      if (args[0] === "network" && args[1] === "connect") {
        await new Promise((r) => setTimeout(r, 25));
        connectCalls += 1;
        liveAttached = true;
        return { exitCode: 0, stdout: "", stderr: "" };
      }
      if (args[0] === "network" && args[1] === "disconnect") {
        await new Promise((r) => setTimeout(r, 15));
        disconnectCalls += 1;
        liveAttached = false;
        return { exitCode: 0, stdout: "", stderr: "" };
      }
      if (args[0] === "network" && args[1] === "inspect") {
        return {
          exitCode: 0,
          stdout: JSON.stringify([
            {
              Containers: liveAttached
                ? { c1: { Name: "/fullmagvalid-remote-runner-runner-solver-1" } }
                : {},
            },
          ]),
          stderr: "",
        };
      }
      return { exitCode: 0, stdout: "", stderr: "" };
    };

    try {
      const reg = new RefcountedNetworkRegistry({ stateFile, dockerExec });
      const ctr = "fullmagvalid-remote-runner-runner-solver-1";
      const net = "fullmag-worktree-valid-slot-2_default";

      const [a1, a2, a3] = await Promise.all([
        reg.attach(ctr, net, "att-1"),
        reg.attach(ctr, net, "att-2"),
        reg.attach(ctr, net, "att-3"),
      ]);
      assert.equal(connectCalls, 1);
      assert.equal([a1, a2, a3].filter((r) => r.connectedNow).length, 1);
      assert.equal(Math.max(a1.activeCount, a2.activeCount, a3.activeCount), 3);

      // Duplicate attach and duplicate detach of already-removed attempt are idempotent
      const dupAttach = await reg.attach(ctr, net, "att-1");
      assert.equal(dupAttach.connectedNow, false);
      assert.equal(dupAttach.activeCount, 3);
      assert.equal(connectCalls, 1);

      await reg.detach(ctr, net, "att-1");
      const dupDetach = await reg.detach(ctr, net, "att-1");
      assert.equal(dupDetach.disconnectedNow, false);
      assert.equal(dupDetach.activeCount, 2);
      assert.equal(disconnectCalls, 0);

      // Simulate container recreated/disconnected externally while provisioner was stopped
      liveAttached = false;
      const regRestarted = new RefcountedNetworkRegistry({ stateFile, dockerExec });
      await regRestarted.reconcileOnStartup();

      // Stale attempts were pruned, so next attach performs a fresh 0 -> 1 docker network connect
      const fresh = await regRestarted.attach(ctr, net, "att-fresh");
      assert.equal(fresh.connectedNow, true);
      assert.equal(fresh.activeCount, 1);
      assert.equal(connectCalls, 2);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("runs 3 independent claim loops (fast_rpc, cleanup/reconcile, build_up), executes git_diff_files & cleanup <2s during slow build_up, and syncs slots", async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-loops-e2e-"));
    const mainRepo = path.join(dir, "fullmag");
    mkdirSync(path.join(mainRepo, "scripts"), { recursive: true });
    writeFileSync(path.join(mainRepo, "scripts", "docker_dev.py"), "# stub\n");

    let simulateLongDiff = false;
    // Initialize real temporary git repo with two commits to test real git_diff_files fast_rpc
    execFileSync("git", ["init", "-b", "master"], { cwd: mainRepo, stdio: "ignore" });
    execFileSync("git", ["config", "user.email", "test@fullmag.local"], { cwd: mainRepo, stdio: "ignore" });
    execFileSync("git", ["config", "user.name", "Fullmag Test"], { cwd: mainRepo, stdio: "ignore" });
    mkdirSync(path.join(mainRepo, "crates", "fullmag-fem", "src"), { recursive: true });
    writeFileSync(path.join(mainRepo, "crates", "fullmag-fem", "src", "lib.rs"), "pub fn v1() {}\n");
    execFileSync("git", ["add", "."], { cwd: mainRepo, stdio: "ignore" });
    execFileSync("git", ["commit", "-m", "base"], { cwd: mainRepo, stdio: "ignore" });
    const baseSha = execFileSync("git", ["rev-parse", "HEAD"], { cwd: mainRepo, encoding: "utf8" }).trim();

    writeFileSync(path.join(mainRepo, "crates", "fullmag-fem", "src", "lib.rs"), "pub fn v2() {}\n");
    writeFileSync(path.join(mainRepo, "crates", "fullmag-fem", "src", "gpu.rs"), "pub fn kernel() {}\n");
    execFileSync("git", ["add", "."], { cwd: mainRepo, stdio: "ignore" });
    execFileSync("git", ["commit", "-m", "head"], { cwd: mainRepo, stdio: "ignore" });
    const headSha = execFileSync("git", ["rev-parse", "HEAD"], { cwd: mainRepo, encoding: "utf8" }).trim();

    const store = new TestLabStore({
      dbPath: ":memory:",
      artifactsDir: path.join(dir, "artifacts"),
    });
    const server = createPortalServer({ store, provisionerToken: "prov-tok" });
    await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
    const portalUrl = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
    const abortController = new AbortController();

    let releaseSlowBuild!: () => void;
    const slowBuildGate = new Promise<void>((resolve) => {
      releaseSlowBuild = resolve;
    });
    let buildStartedResolve!: () => void;
    const buildStarted = new Promise<void>((resolve) => {
      buildStartedResolve = resolve;
    });

    const dockerNetCalls: string[][] = [];
    const attachedInDocker = new Set<string>();
    const execCalls: string[][] = [];
    const stateFile = path.join(dir, "network-attachments.json");
    const networkRegistry = new RefcountedNetworkRegistry({
      stateFile,
      dockerExec: async (args: string[]) => {
        dockerNetCalls.push(args);
        if (args[0] === "network" && args[1] === "connect") {
          attachedInDocker.add(`${args[args.length - 1]}@${args[args.length - 2]}`);
        } else if (args[0] === "network" && args[1] === "disconnect") {
          attachedInDocker.delete(`${args[args.length - 1]}@${args[args.length - 2]}`);
        } else if (args[0] === "network" && args[1] === "inspect") {
          const netName = args[2];
          const containers: Record<string, { Name: string }> = {};
          let idx = 0;
          for (const entry of attachedInDocker) {
            const [ctrName, attachedNet] = entry.split("@");
            if (attachedNet === netName && ctrName) {
              idx += 1;
              containers[`c${idx}`] = { Name: ctrName };
            }
          }
          return { exitCode: 0, stdout: JSON.stringify([{ Containers: containers }]), stderr: "" };
        }
        return { exitCode: 0, stdout: "[]", stderr: "" };
      },
    });

    const slotPool = new SlotPoolManager({
      mainRepo,
      projectRoot: dir,
      nodeId: "eos",
      maxSlots: 2,
      diskProbe: async () => ({ freeBytes: 80 * 1024 ** 3, usedPct: 40 }),
      execCommand: async (bin: string, args: string[]) => {
        execCalls.push([bin, ...args]);
        if (args.includes("scripts/docker_dev.py") && args.includes("up")) {
          if (args.some((a) => a.endsWith("valid-slot-1"))) {
            buildStartedResolve();
            await slowBuildGate;
          }
        }
        return { exitCode: 0, stdout: storageReply(args), stderr: "" };
      },
      checkReadiness: async ({ commitSha, needsUi }: { commitSha: string; needsUi: boolean }) => ({
        cleanGit: true,
        backendCommitSha: commitSha,
        frontendHttpOk: needsUi,
      }),
    });

    let loopsPromise: Promise<void> | null = null;
    try {
      // Register node online
      await fetch(`${portalUrl}/api/provisioner/heartbeat`, {
        method: "POST",
        headers: { "Content-Type": "application/json", Authorization: "Bearer prov-tok" },
        body: JSON.stringify({
          node_id: "eos",
          hostname: "eos",
          capabilities: ["fullmag-checkout-provision"],
          checkouts: [],
        }),
      });

      // Pre-attach runner-solver-1 to valid-slot-2_default for two Multi-GPU attempts
      await networkRegistry.attach(
        "testlab-runner-solver-1",
        "fullmag-worktree-valid-slot-2_default",
        "att-mgpu-1",
      );
      await networkRegistry.attach(
        "testlab-runner-solver-1",
        "fullmag-worktree-valid-slot-2_default",
        "att-mgpu-2",
      );

      loopsPromise = runConcurrentProvisionerLoops({
        portalUrl,
        token: "prov-tok",
        nodeId: "eos",
        mainRepo,
        slotPool,
        networkRegistry,
        signal: abortController.signal,
        waitMs: 400,
        pollIdleMs: 20,
        execCommand: async (bin: string, args: string[], opts?: { cwd?: string }) => {
          if (bin === "git") {
            if (simulateLongDiff && args.includes("diff")) {
              return defaultExecCommand(process.execPath, ["-e",
                'process.stdout.write("docs/abc.md\\n".repeat(25000) + "testlab/package.json\\n")',
              ]);
            }
            const stdout = execFileSync(bin, args, { cwd: opts?.cwd ?? mainRepo, encoding: "utf8" });
            return { exitCode: 0, stdout, stderr: "" };
          }
          execCalls.push([bin, ...args]);
          if (bin === "docker" && args[0] === "ps") {
            const project = slotProject(1);
            return {
              exitCode: 0,
              stdout: project + "-backend-1\tUp (healthy)\t\t" + project + "\tunrelated," + project + "_fullmag",
              stderr: "",
            };
          }
          return { exitCode: 0, stdout: "", stderr: "" };
        },
      });

      // 1. Enqueue a long-running build_up job on valid-slot-1
      const slowBuildJob = store.enqueueProvisionJob({
        attempt_id: null,
        node_id: "eos",
        lane: "build_up",
        priority: 50,
        requested_commit_sha: baseSha,
        payload: {
          worker_id: "runner-solver-1",
          checkout_id: "master",
          target_commit: baseSha,
          needs_frontend: false,
          mode: "reuse_or_build",
          ephemeral_attempt_id: "att-slow-build",
        },
      });

      await buildStarted;
      // Confirm valid-slot-1 preparing state was synced to Hub via POST /api/provisioner/slots/sync
      const slotsDuringBuild = store.listProvisionSlots("eos");
      assert.equal(slotsDuringBuild.find((s) => s.slot_id === "valid-slot-1")?.state, "preparing");

      // 2. While build_up is still blocked, dispatch fast_rpc git_diff_files AND a cleanup job; both must finish in < 2000ms!
      const t0 = Date.now();
      const [diffResult, cleanupDone] = await Promise.all([
        dispatchFastRpcToProvisioner(store, {
          nodeId: "eos",
          rpcKind: "git_diff_files",
          payload: { base_sha: baseSha, head_sha: headSha },
          timeoutMs: 2000,
        }),
        (async () => {
          const cleanJob = store.enqueueProvisionJob({
            node_id: "eos",
            lane: "cleanup",
            priority: 100,
            payload: {
              mode: "cleanup",
              worker_id: "runner-solver-1",
              ephemeral_attempt_id: "att-mgpu-1",
              backend_container: "fullmag-worktree-valid-slot-2-backend-1",
              ephemeral_dir: "/tmp/testlab-ephemeral-att_mgpu_1",
              attached_network: "fullmag-worktree-valid-slot-2_default",
              attached_container: "testlab-runner-solver-1",
            },
          });
          while (Date.now() - t0 < 2000) {
            const rec = store.getProvisionJob(cleanJob.job_id);
            if (rec?.status === "completed" || rec?.status === "failed") return rec;
            await new Promise((r) => setTimeout(r, 15));
          }
          throw new Error("Cleanup timed out behind build_up!");
        })(),
      ]);
      const elapsedWhileBuildingMs = Date.now() - t0;
      assert.ok(elapsedWhileBuildingMs < 2000, `Expected <2000ms while build running, got ${elapsedWhileBuildingMs}ms`);
      assert.equal(store.getProvisionJob(slowBuildJob.job_id)?.status, "claimed");
      assert.deepEqual(
        (diffResult.changed_files as string[]).sort(),
        ["crates/fullmag-fem/src/gpu.rs", "crates/fullmag-fem/src/lib.rs"],
      );
      assert.equal(cleanupDone.status, "completed");
      // att-mgpu-2 is still active on valid-slot-2_default, so disconnect MUST NOT have been called!
      assert.deepEqual(
        networkRegistry.getActiveAttempts("testlab-runner-solver-1", "fullmag-worktree-valid-slot-2_default"),
        ["att-mgpu-2"],
      );
      assert.equal(dockerNetCalls.filter((c) => c[1] === "disconnect").length, 0);
      assert.equal(execCalls.some((c) => c.includes("--force")), false);

      // A subprocess can exit successfully with more paths than the runner captured.
      simulateLongDiff = true;
      await assert.rejects(() => dispatchFastRpcToProvisioner(store, {
        nodeId: "eos",
        rpcKind: "git_diff_files",
        payload: { base_sha: baseSha, head_sha: headSha },
        timeoutMs: 5000,
      }), (err: unknown) => (err as { code?: string }).code === "GIT_DIFF_TRUNCATED");

      // Release slow build and wait for completion
      releaseSlowBuild();
      const waitDeadline = Date.now() + 3000;
      while (Date.now() < waitDeadline) {
        const b = store.getProvisionJob(slowBuildJob.job_id);
        if (b?.status === "completed" || b?.status === "failed") break;
        await new Promise((r) => setTimeout(r, 15));
      }
      assert.equal(store.getProvisionJob(slowBuildJob.job_id)?.status, "completed");
      assert.equal(store.getProvisionJob(slowBuildJob.job_id)?.result?.attached_network, slotProject(1) + "_fullmag");
      assert.equal(store.getProvisionJob(slowBuildJob.job_id)?.result?.backend_container, slotProject(1) + "-backend-1");
      assert.equal(store.listProvisionSlots("eos").find((s) => s.slot_id === "valid-slot-1")?.state, "leased");

      abortController.abort();
      await loopsPromise;
    } finally {
      releaseSlowBuild();
      abortController.abort();
      await loopsPromise?.catch(() => {});
      server.closeAllConnections();
      await new Promise<void>((resolve) => server.close(() => resolve()));
      store.close();
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("hydrates healthy pre-existing slots and evicts broken pre-existing slots or failed promotion resets in SlotPoolManager", async () => {
    const root = mkdtempSync(path.join(os.tmpdir(), "fmv-slot-hydrate-"));
    const mainRepo = path.join(root, "fullmag");
    const slot1Dir = path.join(root, "worktrees", "valid-slot-1");
    const slot2Dir = path.join(root, "worktrees", "valid-slot-2");
    mkdirSync(slot1Dir, { recursive: true });
    mkdirSync(slot2Dir, { recursive: true });
    const sha1 = "1".repeat(40);
    const commands: string[][] = [];
    let shouldFailReset = false;

    const pool = new SlotPoolManager({
      mainRepo,
      projectRoot: root,
      nodeId: "eos",
      maxSlots: 2,
      diskProbe: async () => ({ freeBytes: 80 * 1024 ** 3, usedPct: 40 }),
      execCommand: async (bin: string, args: string[]) => {
        commands.push([bin, ...args]);
        if (bin === "git" && args.includes("rev-parse") && args.includes(slot1Dir)) {
          return { exitCode: 0, stdout: `${sha1}\n`, stderr: "" };
        }
        if (bin === "git" && args.includes("rev-parse") && args.includes(slot2Dir)) {
          return { exitCode: 1, stdout: "", stderr: "broken worktree" };
        }
        return { exitCode: 0, stdout: storageReply(args), stderr: "" };
      },
      checkReadiness: async ({ slotId, commitSha, needsUi }: { slotId: string; commitSha: string; needsUi: boolean }) => ({
        cleanGit: slotId === "valid-slot-1",
        backendCommitSha: slotId === "valid-slot-1" ? commitSha : null,
        frontendHttpOk: needsUi ? false : false,
      }),
      resetSession: async () => {
        if (shouldFailReset) {
          throw new Error("backend /v2/sessions returned 500");
        }
      },
    });

    try {
      await pool.reconcileOnStartup();
      assert.equal(pool.getSlot("valid-slot-1")?.state, "warm_idle");
      assert.equal(pool.getSlot("valid-slot-1")?.current_commit_sha, sha1);
      assert.equal(pool.getSlot("valid-slot-2")?.state, "empty");
      assert.ok(
        commands.some(
          (c) =>
            c.includes("scripts/worktree_lifecycle.py") &&
            c.includes("close") &&
            c.includes("valid-slot-2") &&
            c.includes("--allow-unmerged"),
        ),
      );

      // Promoting frontend when resetSession throws must evict slot back to empty, never leave it stuck in promoting_frontend
      shouldFailReset = true;
      const poolPromo = new SlotPoolManager({
        mainRepo,
        projectRoot: root,
        nodeId: "eos",
        maxSlots: 2,
        diskProbe: async () => ({ freeBytes: 80 * 1024 ** 3, usedPct: 40 }),
        execCommand: async (bin: string, args: string[]) => {
          commands.push([bin, ...args]);
          return { exitCode: 0, stdout: storageReply(args), stderr: "" };
        },
        checkReadiness: async ({ commitSha, needsUi }: { commitSha: string; needsUi: boolean }) => ({
          cleanGit: true,
          backendCommitSha: commitSha,
          frontendHttpOk: needsUi,
        }),
        resetSession: async () => {
          if (shouldFailReset) {
            throw new Error("session reset failure during promotion");
          }
        },
      });
      shouldFailReset = false;
      await poolPromo.acquireSlot({ attemptId: "att-h", commitSha: sha1, needsUi: false });
      await poolPromo.releaseSlot({ slotId: "valid-slot-1", attemptId: "att-h" });

      shouldFailReset = true;
      await assert.rejects(
        () => poolPromo.acquireSlot({ attemptId: "att-ui", commitSha: sha1, needsUi: true }),
        /session reset failure during promotion/,
      );
      assert.equal(poolPromo.getSlot("valid-slot-1")?.state, "empty");
      assert.equal(commands.some((c) => c.includes("--force")), false);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });

  it("resolves the provisioner checkout from the module path even outside the current repository", async () => {
    // The solver test image contains only testlab/. Exercise a full checkout layout
    // using the actual provisioner files, independently of the test runner's cwd.
    const repo = realpathSync(mkdtempSync(path.join(os.tmpdir(), "fmv checkout-")));
    try {
      const entry = "adapters/fullmag-provisioner/server.mjs";
      for (const file of [
        entry,
        "adapters/fullmag-provisioner/build-inventory.mjs",
        "adapters/fullmag-provisioner/network-attachments.mjs",
        "adapters/fullmag-provisioner/slot-pool.mjs",
        "workers/common/src/gpu-visibility.mjs",
      ]) {
        const destination = path.join(repo, "testlab", file);
        mkdirSync(path.dirname(destination), { recursive: true });
        copyFileSync(new URL("../../../" + file, import.meta.url), destination);
      }
      mkdirSync(path.join(repo, "scripts"));
      writeFileSync(path.join(repo, "scripts", "docker_dev.py"), "# entry point marker\n");
      const { MODULE_REPO_ROOT, resolveMainRepo } = await import(
        pathToFileURL(path.join(repo, "testlab", entry)).href
      );
      assert.equal(MODULE_REPO_ROOT, repo);
      const resolved = resolveMainRepo(MODULE_REPO_ROOT);
      assert.equal(resolved, repo);
      assert.ok(existsSync(path.join(resolved, "scripts", "docker_dev.py")));
    } finally {
      rmSync(repo, { recursive: true, force: true });
    }
  });

  it("hydrates actively-attached slots as leased across provisioner restart without hijacking or evicting in-flight runs", async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-restart-leased-"));
    const root = path.join(dir, "workspace");
    const mainRepo = path.join(root, "fullmag");
    const slot1Dir = path.join(root, "worktrees", "valid-slot-1");
    const slot2Dir = path.join(root, "worktrees", "valid-slot-2");
    mkdirSync(slot1Dir, { recursive: true });
    mkdirSync(slot2Dir, { recursive: true });

    const shaInFlight = "a".repeat(40);
    const shaNextRun = "b".repeat(40);
    const stateFile = path.join(dir, "network-attachments.json");
    const resetCalls: string[] = [];
    const closedSlots: string[] = [];
    const dockerNetCalls: string[][] = [];

    // Pre-populate persisted network-attachments.json simulating an active attempt before provisioner restart
    const preRestartRegistry = new RefcountedNetworkRegistry({
      stateFile,
      dockerExec: async (args: string[]) => {
        dockerNetCalls.push(args);
        return { exitCode: 0, stdout: "", stderr: "" };
      },
    });
    await preRestartRegistry.attach(
      "testlab-runner-solver-1",
      slotProject(1) + "_fullmag",
      "att-in-flight-1",
    );

    const store = new TestLabStore({
      dbPath: path.join(dir, "hub.sqlite"),
      artifactsDir: path.join(dir, "artifacts"),
    });
    const provToken = "prov-restart-tok";
    const server = createPortalServer({
      store,
      provisionerToken: provToken,
    });
    await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
    const portalUrl = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;

    const restartedRegistry = new RefcountedNetworkRegistry({
      stateFile,
      dockerExec: async (args: string[]) => {
        dockerNetCalls.push(args);
        if (args[0] === "network" && args[1] === "inspect") {
          return {
            exitCode: 0,
            stdout: JSON.stringify([
              {
                Name: args[2],
                Containers: {
                  c1: { Name: "/testlab-runner-solver-1" },
                },
              },
            ]),
            stderr: "",
          };
        }
        return { exitCode: 0, stdout: "", stderr: "" };
      },
    });

    let slot2Head = shaInFlight;
    const mockExecCommand = async (bin: string, args: string[]) => {
      if (args.includes("scripts/fullmag_storage.py")) return { exitCode: 0, stdout: storageReply(args), stderr: "" };
      if (bin === "git" && args.includes("rev-parse") && args.includes(slot1Dir)) {
        return { exitCode: 0, stdout: `${shaInFlight}\n`, stderr: "" };
      }
      if (bin === "git" && args.includes("rev-parse") && args.includes(slot2Dir)) {
        return { exitCode: 0, stdout: `${slot2Head}\n`, stderr: "" };
      }
      if (args.includes("scripts/worktree_lifecycle.py") && args.includes("close")) {
        const idx = args.indexOf("--task-id");
        if (idx >= 0 && args[idx + 1]) closedSlots.push(args[idx + 1]!);
      }
      if (bin === "git" && args.includes("worktree") && args.includes("add") && args.includes(slot2Dir)) {
        slot2Head = args.at(-1) ?? shaNextRun;
        mkdirSync(slot2Dir, { recursive: true });
      }
      if (bin === "docker" && args[0] === "ps") {
        return {
          exitCode: 0,
          stdout: [
            `${slotProject(1)}-backend-1\tUp 5 minutes (healthy)\t\t${slotProject(1)}\t${slotProject(1)}_fullmag`,
            `${slotProject(2)}-backend-1\tUp 5 minutes (healthy)\t\t${slotProject(2)}\t${slotProject(2)}_fullmag`,
          ].join("\n"),
          stderr: "",
        };
      }
      if (bin === "docker" && args[0] === "inspect") {
        return {
          exitCode: 0,
          stdout: JSON.stringify({
            [slotProject(1) + "_fullmag"]: { IPAddress: "172.28.1.2" },
            [slotProject(2) + "_fullmag"]: { IPAddress: "172.28.2.2" },
          }),
          stderr: "",
        };
      }
      if (bin === "docker" && args[0] === "exec" && args.includes("test") && args.includes("-e")) {
        return { exitCode: 1, stdout: "", stderr: "" };
      }
      return { exitCode: 0, stdout: "", stderr: "" };
    };

    const restartedPool = new SlotPoolManager({
      mainRepo,
      projectRoot: root,
      nodeId: "eos",
      maxSlots: 2,
      diskProbe: async () => ({ freeBytes: 80 * 1024 ** 3, usedPct: 35 }),
      execCommand: mockExecCommand,
      checkReadiness: async ({ slotId }: { slotId: string }) => ({
        cleanGit: true,
        backendCommitSha: slotId === "valid-slot-1" ? shaInFlight : slot2Head,
        frontendHttpOk: false,
      }),
      resetSession: async ({ slotId }: { slotId: string }) => {
        resetCalls.push(slotId);
      },
    });

    const abortController = new AbortController();
    let loopsPromise: Promise<void> | null = null;

    try {
      store.upsertRunnerNode({
        node_id: "eos",
        hostname: "eos",
        display_name: "eos",
        capabilities: ["fullmag-checkout-provision", "slot-pool-v4"],
        gpu_available: true,
      });

      loopsPromise = runConcurrentProvisionerLoops({
        portalUrl,
        token: provToken,
        nodeId: "eos",
        mainRepo,
        projectRoot: root,
        slotPool: restartedPool,
        networkRegistry: restartedRegistry,
        execCommand: mockExecCommand,
        waitMs: 50,
        pollIdleMs: 15,
        signal: abortController.signal,
      });

      // Wait until Hub receives initial slot sync after reconcileOnStartup
      const syncDeadline = Date.now() + 3000;
      while (Date.now() < syncDeadline) {
        const synced = store.listProvisionSlots("eos");
        if (synced.length === 2) break;
        await new Promise((r) => setTimeout(r, 15));
      }

      assert.equal(restartedPool.getSlot("valid-slot-1")?.state, "leased");
      assert.equal(restartedPool.getSlot("valid-slot-1")?.leased_attempt_id, "att-in-flight-1");
      assert.equal(restartedPool.getSlot("valid-slot-2")?.state, "warm_idle");
      assert.equal(
        store.listProvisionSlots("eos").find((s) => s.slot_id === "valid-slot-1")?.state,
        "leased",
      );

      // Enqueue a new build_up job for shaInFlight (same commit!) -> MUST NOT hijack or reset valid-slot-1; must allocate valid-slot-2!
      const secondRunJob = store.enqueueProvisionJob({
        node_id: "eos",
        lane: "build_up",
        requested_commit_sha: shaInFlight,
        payload: {
          mode: "reuse_or_build",
          worker_id: "runner-solver-1",
          ephemeral_attempt_id: "att-concurrent-2",
          checkout_id: "master",
          target_commit: shaInFlight,
          needs_frontend: false,
        },
      });
      const buildDeadline = Date.now() + 3000;
      while (Date.now() < buildDeadline) {
        const rec = store.getProvisionJob(secondRunJob.job_id);
        if (rec?.status === "completed" || rec?.status === "failed") break;
        await new Promise((r) => setTimeout(r, 15));
      }
      const secondCompleted = store.getProvisionJob(secondRunJob.job_id);
      assert.equal(secondCompleted?.status, "completed");
      assert.equal(secondCompleted?.result?.slot_id, "valid-slot-2");
      assert.deepEqual(resetCalls, ["valid-slot-2"], "valid-slot-1 must never be reset while leased");
      assert.equal(closedSlots.includes("valid-slot-1"), false);

      // Now finish the pre-restart attempt via cleanup job (without explicit slot_id -> resolved via hydrated attemptToSlot!)
      const finishInFlight = store.enqueueProvisionJob({
        node_id: "eos",
        lane: "cleanup",
        payload: {
          mode: "cleanup",
          worker_id: "runner-solver-1",
          ephemeral_attempt_id: "att-in-flight-1",
          ephemeral_dir: "/tmp/testlab-ephemeral-att-in-flight-1",
          backend_container: slotProject(1) + "-backend-1",
          attached_network: slotProject(1) + "_fullmag",
          attached_container: "testlab-runner-solver-1",
        },
      });
      const cleanDeadline = Date.now() + 3000;
      while (Date.now() < cleanDeadline) {
        const rec = store.getProvisionJob(finishInFlight.job_id);
        if (rec?.status === "completed" || rec?.status === "failed") break;
        await new Promise((r) => setTimeout(r, 15));
      }
      assert.equal(store.getProvisionJob(finishInFlight.job_id)?.status, "completed");
      assert.equal(restartedPool.getSlot("valid-slot-1")?.state, "warm_idle");
      assert.equal(restartedPool.getSlot("valid-slot-1")?.leased_attempt_id, null);

      abortController.abort();
      await loopsPromise;
    } finally {
      abortController.abort();
      await loopsPromise?.catch(() => {});
      server.closeAllConnections();
      await new Promise<void>((resolve) => server.close(() => resolve()));
      store.close();
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("executes LATE_UI_CHECKOUT cleanup preserving warm frontend slot and refuses to release recorder or concurrently leased slots", async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-late-ui-cleanup-"));
    const mainRepo = path.join(dir, "fullmag");
    const dbPath = path.join(dir, "hub.sqlite");
    const artifactsDir = path.join(dir, "artifacts");
    const stateFile = path.join(dir, "network-attachments.json");
    mkdirSync(mainRepo, { recursive: true });
    mkdirSync(artifactsDir, { recursive: true });
    writeFileSync(path.join(mainRepo, "README.md"), "repo\n");
    execFileSync("git", ["init", "-b", "master"], { cwd: mainRepo, stdio: "ignore" });
    execFileSync("git", ["config", "user.email", "test@fullmag.local"], { cwd: mainRepo, stdio: "ignore" });
    execFileSync("git", ["config", "user.name", "Test"], { cwd: mainRepo, stdio: "ignore" });
    execFileSync("git", ["add", "."], { cwd: mainRepo, stdio: "ignore" });
    execFileSync("git", ["commit", "-m", "initial"], { cwd: mainRepo, stdio: "ignore" });
    const shaUi = execFileSync("git", ["rev-parse", "HEAD"], { cwd: mainRepo, encoding: "utf8" }).trim();

    const store = new TestLabStore({ dbPath, artifactsDir });
    const server = createPortalServer({ store, provisionerToken: "prov-tok" });
    await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
    const port = (server.address() as AddressInfo).port;
    const baseUrl = `http://127.0.0.1:${port}`;
    const abortController = new AbortController();
    let loopsPromise: Promise<void> | undefined;

    try {
      const resetCalls: string[] = [];
      const execStub = async (bin: string, args: string[]) => {
        if (bin === "python3" && args.includes("scripts/fullmag_storage.py")) {
          return { exitCode: 0, stdout: storageReply(args), stderr: "" };
        }
        if (bin === "python3" && args.includes("scripts/docker_dev.py")) {
          return { exitCode: 0, stdout: "ok", stderr: "" };
        }
        if (bin === "docker") {
          if (args[0] === "exec") return { exitCode: 0, stdout: "CLEAN", stderr: "" };
          if (args[0] === "network") return { exitCode: 0, stdout: "", stderr: "" };
          if (args[0] === "ps") return { exitCode: 0, stdout: "", stderr: "" };
          return { exitCode: 0, stdout: "[]", stderr: "" };
        }
        if (bin === "git") return defaultExecCommand(bin, args);
        return { exitCode: 0, stdout: "", stderr: "" };
      };

      const pool = new SlotPoolManager({
        mainRepo,
        projectRoot: dir,
        nodeId: "eos",
        maxSlots: 2,
        execCommand: execStub,
        diskProbe: async () => ({ freeBytes: 200 * 1024 ** 3, usedPct: 10 }),
        checkReadiness: async ({ composeProject }) => ({
          cleanGit: true,
          backendCommitSha: shaUi,
          frontendHttpOk: true,
          backendApiUrl: `http://${composeProject}-backend-1:8081`,
          frontendUrl: `http://${composeProject}-frontend-1:8080`,
        }),
        resetSession: async ({ slotId }) => {
          resetCalls.push(slotId);
        },
      });

      const netReg = new RefcountedNetworkRegistry({
        stateFile,
        dockerExec: async (args: string[]) => {
          if (args[0] === "network" && args[1] === "inspect") {
            return {
              exitCode: 0,
              stdout: JSON.stringify([
                {
                  Name: args[2],
                  Containers: {
                    c1: { Name: "/testlab-runner-ui-1" },
                  },
                },
              ]),
              stderr: "",
            };
          }
          return { exitCode: 0, stdout: "", stderr: "" };
        },
      });

      // Acquire slot 1 for a UI attempt that will later be abandoned and cleaned via LATE_UI_CHECKOUT.
      const lease1 = await pool.acquireSlot({ attemptId: "att_late_ui_1", commitSha: shaUi, needsUi: true });
      assert.equal(lease1.slotId, "valid-slot-1");
      await netReg.attach("testlab-runner-ui-1", `${lease1.composeProject}_fullmag`, "att_late_ui_1");

      // Acquire slot 2 for an active recorder session (no attemptId).
      const leaseRec = await pool.acquireSlot({
        attemptId: null,
        recorderSessionId: "rec_active_1",
        commitSha: shaUi,
        needsUi: true,
      });
      assert.equal(leaseRec.slotId, "valid-slot-2");

      // Direct SlotPoolManager guard: releaseSlot without matching recorderSessionId must throw SLOT_LEASE_MISMATCH.
      await assert.rejects(
        () => pool.releaseSlot({ slotId: "valid-slot-2", attemptId: "att_stale_ui", recorderSessionId: null }),
        (err: any) => err?.code === "SLOT_LEASE_MISMATCH",
      );
      assert.equal(pool.getSlot("valid-slot-2")?.state, "leased");
      assert.equal(pool.getSlot("valid-slot-2")?.leased_recorder_session_id, "rec_active_1");

      loopsPromise = runConcurrentProvisionerLoops({
        portalUrl: baseUrl,
        token: "prov-tok",
        nodeId: "eos",
        mainRepo,
        maxSlots: 2,
        slotPool: pool,
        networkRegistry: netReg,
        execCommand: execStub,
        runnerUiContainer: "testlab-runner-ui-1",
        runnerSolverContainer: "testlab-runner-solver-1",
        pollIdleMs: 25,
        signal: abortController.signal,
      });

      const waitForJob = async (jobId: string) => {
        const deadline = Date.now() + 5000;
        while (Date.now() < deadline) {
          const rec = store.getProvisionJob(jobId);
          if (rec?.status === "completed" || rec?.status === "failed") return rec;
          await new Promise((r) => setTimeout(r, 15));
        }
        return store.getProvisionJob(jobId);
      };

      // 1. Late UI cleanup matching the abandoned attempt releases valid-slot-1 cleanly to warm_idle (frontend_ready=true).
      const lateUiJob = store.enqueueProvisionJob({
        node_id: "eos",
        lane: "cleanup",
        slot_id: "valid-slot-1",
        requested_commit_sha: shaUi,
        payload: {
          mode: "cleanup",
          reason: "LATE_UI_CHECKOUT",
          ephemeral_attempt_id: "att_late_ui_1",
          worker_id: "runner-ui-orion",
          checkout_id: "valid-slot-1",
          needs_frontend: true,
          backend_container: `${lease1.composeProject}-backend-1`,
          ephemeral_dir: "/tmp/testlab-ephemeral-att_late_ui_1",
          attached_network: `${lease1.composeProject}_fullmag`,
          attached_container: "testlab-runner-ui-1",
        },
      });
      const lateDone = await waitForJob(lateUiJob.job_id);
      assert.equal(lateDone?.status, "completed");
      assert.equal(pool.getSlot("valid-slot-1")?.state, "warm_idle");
      assert.equal(pool.getSlot("valid-slot-1")?.frontend_ready, true);
      assert.equal(pool.getSlot("valid-slot-1")?.leased_attempt_id, null);
      assert.deepEqual(resetCalls, ["valid-slot-1"]);

      // 2. A stale LATE_UI_CHECKOUT referencing slot 2 (now leased to rec_active_1) must NOT release the recorder slot.
      const staleRecorderJob = store.enqueueProvisionJob({
        node_id: "eos",
        lane: "cleanup",
        slot_id: "valid-slot-2",
        requested_commit_sha: shaUi,
        payload: {
          mode: "cleanup",
          reason: "LATE_UI_CHECKOUT",
          ephemeral_attempt_id: "att_stale_ui_2",
          worker_id: "runner-ui-orion",
          checkout_id: "valid-slot-2",
          needs_frontend: true,
          backend_container: `${leaseRec.composeProject}-backend-1`,
          ephemeral_dir: "/tmp/testlab-ephemeral-att_stale_ui_2",
          attached_network: `${leaseRec.composeProject}_fullmag`,
          attached_container: "testlab-runner-ui-1",
        },
      });
      const staleRecDone = await waitForJob(staleRecorderJob.job_id);
      assert.equal(staleRecDone?.status, "completed");
      assert.equal(pool.getSlot("valid-slot-2")?.state, "leased");
      assert.equal(pool.getSlot("valid-slot-2")?.leased_recorder_session_id, "rec_active_1");

      // 3. Re-acquire slot 1 for a newer attempt without calling attemptToSlot manually;
      //    a stale LATE_UI_CHECKOUT for an older attempt must NOT release the newer attempt's lease.
      const leaseNew = await pool.acquireSlot({ attemptId: "att_newer_ui_3", commitSha: shaUi, needsUi: true });
      assert.equal(leaseNew.slotId, "valid-slot-1");
      const staleNewJob = store.enqueueProvisionJob({
        node_id: "eos",
        lane: "cleanup",
        slot_id: "valid-slot-1",
        requested_commit_sha: shaUi,
        payload: {
          mode: "cleanup",
          reason: "LATE_UI_CHECKOUT",
          ephemeral_attempt_id: "att_stale_ui_old",
          worker_id: "runner-ui-orion",
          checkout_id: "valid-slot-1",
          needs_frontend: true,
          backend_container: `${lease1.composeProject}-backend-1`,
          ephemeral_dir: "/tmp/testlab-ephemeral-att_stale_ui_old",
          attached_network: `${lease1.composeProject}_fullmag`,
          attached_container: "testlab-runner-ui-1",
        },
      });
      const staleNewDone = await waitForJob(staleNewJob.job_id);
      assert.equal(staleNewDone?.status, "completed");
      assert.equal(pool.getSlot("valid-slot-1")?.state, "leased");
      assert.equal(pool.getSlot("valid-slot-1")?.leased_attempt_id, "att_newer_ui_3");

      abortController.abort();
      await loopsPromise;
    } finally {
      abortController.abort();
      await loopsPromise?.catch(() => {});
      server.closeAllConnections();
      await new Promise<void>((resolve) => server.close(() => resolve()));
      store.close();
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("attaches runner containers with --gw-priority -1 to prevent default gateway hijacking and falls back on legacy Docker CLI", async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-net-gwprio-"));
    try {
      const modernCalls: string[][] = [];
      const modern = new RefcountedNetworkRegistry({
        stateFile: path.join(dir, "modern.json"),
        dockerExec: async (args: string[]) => {
          modernCalls.push(args);
          return { exitCode: 0, stdout: "", stderr: "" };
        },
      });
      const res = await modern.attach(
        "fullmagvalid-remote-runner-runner-ui-1",
        "fullmag-worktree-valid-slot-1_default",
        "att_gw_1",
      );
      assert.equal(res.connectedNow, true);
      assert.deepEqual(modernCalls, [
        [
          "network",
          "connect",
          "--gw-priority",
          "-1",
          "fullmag-worktree-valid-slot-1_default",
          "fullmagvalid-remote-runner-runner-ui-1",
        ],
      ]);

      const legacyCalls: string[][] = [];
      const legacy = new RefcountedNetworkRegistry({
        stateFile: path.join(dir, "legacy.json"),
        dockerExec: async (args: string[]) => {
          legacyCalls.push(args);
          if (args.includes("--gw-priority")) {
            return { exitCode: 125, stdout: "", stderr: "unknown flag: --gw-priority" };
          }
          return { exitCode: 0, stdout: "", stderr: "" };
        },
      });
      const legacyRes = await legacy.attach(
        "fullmagvalid-remote-runner-runner-ui-1",
        "fullmag-worktree-valid-slot-2_default",
        "att_gw_2",
      );
      assert.equal(legacyRes.connectedNow, true);
      assert.deepEqual(legacyCalls, [
        [
          "network",
          "connect",
          "--gw-priority",
          "-1",
          "fullmag-worktree-valid-slot-2_default",
          "fullmagvalid-remote-runner-runner-ui-1",
        ],
        [
          "network",
          "connect",
          "fullmag-worktree-valid-slot-2_default",
          "fullmagvalid-remote-runner-runner-ui-1",
        ],
      ]);

      const oldDaemonCalls: string[][] = [];
      const oldDaemon = new RefcountedNetworkRegistry({
        stateFile: path.join(dir, "old-daemon.json"),
        dockerExec: async (args: string[]) => {
          oldDaemonCalls.push(args);
          if (args.includes("--gw-priority")) {
            return {
              exitCode: 1,
              stdout: "",
              stderr: '"--gw-priority" requires API version 1.48, but the Docker daemon API version is 1.47',
            };
          }
          return { exitCode: 0, stdout: "", stderr: "" };
        },
      });
      const oldDaemonRes = await oldDaemon.attach(
        "fullmagvalid-remote-runner-runner-ui-1",
        "fullmag-worktree-valid-slot-3_default",
        "att_gw_3",
      );
      assert.equal(oldDaemonRes.connectedNow, true);
      assert.equal(oldDaemonCalls.length, 2);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("retries transient post-attempt frontend readiness blips in releaseSlot without evicting healthy slots, but evicts dirty worktrees immediately", async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-release-retry-"));
    const mainRepo = path.join(dir, "fullmag");
    const sha = "a".repeat(40);
    let releasePhase = false;
    let releaseProbes = 0;
    let dirtyMode = false;
    let mismatchMode = false;

    const pool = new SlotPoolManager({
      mainRepo,
      projectRoot: dir,
      nodeId: "eos",
      maxSlots: 2,
      releaseProbeRetries: 3,
      releaseProbeRetryDelayMs: 0,
      diskProbe: async () => ({ freeBytes: 80 * 1024 ** 3, usedPct: 40 }),
      execCommand: async (_bin: string, args: string[]) => ({
        exitCode: 0,
        stdout: storageReply(args),
        stderr: "",
      }),
      checkReadiness: async ({ commitSha, needsUi }: { commitSha: string; needsUi: boolean }) => {
        if (!releasePhase) {
          return { cleanGit: true, backendCommitSha: commitSha, frontendHttpOk: needsUi };
        }
        releaseProbes += 1;
        if (dirtyMode) {
          return { cleanGit: false, backendCommitSha: commitSha, frontendHttpOk: false };
        }
        if (mismatchMode) {
          return { cleanGit: true, backendCommitSha: "b".repeat(40), frontendHttpOk: true };
        }
        // Fail first 2 release probes transiently (simulating busy Next.js dev server), succeed on 3rd.
        return {
          cleanGit: true,
          backendCommitSha: commitSha,
          frontendHttpOk: releaseProbes >= 3,
        };
      },
    });

    try {
      await pool.acquireSlot({ attemptId: "att-rel-1", commitSha: sha, needsUi: true });
      releasePhase = true;
      const released = await pool.releaseSlot({ slotId: "valid-slot-1", attemptId: "att-rel-1" });
      assert.equal(released.state, "warm_idle");
      assert.equal(released.frontend_ready, true);
      assert.equal(releaseProbes, 3);

      // Re-acquire and verify a dirty git worktree fails fast on probe 1 without retrying.
      releasePhase = false;
      await pool.acquireSlot({ attemptId: "att-rel-2", commitSha: sha, needsUi: true });
      releasePhase = true;
      releaseProbes = 0;
      dirtyMode = true;
      const evicted = await pool.releaseSlot({ slotId: "valid-slot-1", attemptId: "att-rel-2" });
      assert.equal(evicted.state, "empty");
      assert.equal(releaseProbes, 1);

      // Re-acquire and verify a deterministic backend commit mismatch fails fast on probe 1 without retrying.
      releasePhase = false;
      dirtyMode = false;
      await pool.acquireSlot({ attemptId: "att-rel-3", commitSha: sha, needsUi: true });
      releasePhase = true;
      releaseProbes = 0;
      mismatchMode = true;
      const mismatched = await pool.releaseSlot({ slotId: "valid-slot-1", attemptId: "att-rel-3" });
      assert.equal(mismatched.state, "empty");
      assert.equal(releaseProbes, 1);

      // Verify transient git status timeout (exitCode 124 -> cleanGit=false, dirtyGit=false) retries in default readiness probe
      // and retains the healthy warm_idle slot instead of evicting on probe 1.
      let gitStatusCalls = 0;
      const poolGitTimeout = new SlotPoolManager({
        mainRepo,
        projectRoot: dir,
        nodeId: "eos",
        maxSlots: 2,
        releaseProbeRetries: 3,
        releaseProbeRetryDelayMs: 0,
        diskProbe: async () => ({ freeBytes: 80 * 1024 ** 3, usedPct: 40 }),
        execCommand: async (bin: string, args: string[]) => {
          if (bin === "git" && args.includes("status")) {
            gitStatusCalls += 1;
            if (gitStatusCalls === 2) {
              // Simulate transient timeout during first releaseSlot probe (call 1 was acquireSlot)
              return { exitCode: 124, stdout: "", stderr: "timed out" };
            }
            return { exitCode: 0, stdout: "", stderr: "" };
          }
          if (bin === "git" && args.includes("rev-parse")) {
            return { exitCode: 0, stdout: `${sha}\n`, stderr: "" };
          }
          if (bin === "docker" && args[0] === "exec") {
            if (args.some((a) => a.includes("openapi.json"))) {
              return { exitCode: 0, stdout: `${sha}\n`, stderr: "" };
            }
            return { exitCode: 0, stdout: "307\n", stderr: "" };
          }
          return { exitCode: 0, stdout: storageReply(args), stderr: "" };
        },
      });
      await poolGitTimeout.acquireSlot({ attemptId: "att-git-to", commitSha: sha, needsUi: true });
      const recovered = await poolGitTimeout.releaseSlot({ slotId: "valid-slot-1", attemptId: "att-git-to" });
      assert.equal(recovered.state, "warm_idle");
      assert.equal(recovered.frontend_ready, true);
      assert.ok(gitStatusCalls >= 3, `Expected retry after transient git status timeout, got ${gitStatusCalls} calls`);

      // Verify genuinely dirty git status (exitCode 0 + modified file output) via default readiness probe
      // evicts immediately on probe 1 without retrying.
      let dirtyGitStatusCalls = 0;
      const poolGitDirty = new SlotPoolManager({
        mainRepo,
        projectRoot: dir,
        nodeId: "eos",
        maxSlots: 2,
        releaseProbeRetries: 3,
        releaseProbeRetryDelayMs: 0,
        diskProbe: async () => ({ freeBytes: 80 * 1024 ** 3, usedPct: 40 }),
        execCommand: async (bin: string, args: string[]) => {
          if (bin === "git" && args.includes("status")) {
            dirtyGitStatusCalls += 1;
            if (dirtyGitStatusCalls >= 2) {
              return { exitCode: 0, stdout: " M crates/fullmag-fem/src/lib.rs\n", stderr: "" };
            }
            return { exitCode: 0, stdout: "", stderr: "" };
          }
          if (bin === "git" && args.includes("rev-parse")) {
            return { exitCode: 0, stdout: `${sha}\n`, stderr: "" };
          }
          if (bin === "docker" && args[0] === "exec") {
            if (args.some((a) => a.includes("openapi.json"))) {
              return { exitCode: 0, stdout: `${sha}\n`, stderr: "" };
            }
            return { exitCode: 0, stdout: "307\n", stderr: "" };
          }
          return { exitCode: 0, stdout: storageReply(args), stderr: "" };
        },
      });
      await poolGitDirty.acquireSlot({ attemptId: "att-git-dirty", commitSha: sha, needsUi: true });
      const evictedDirty = await poolGitDirty.releaseSlot({ slotId: "valid-slot-1", attemptId: "att-git-dirty" });
      assert.equal(evictedDirty.state, "empty");
      assert.equal(dirtyGitStatusCalls, 2, "Expected immediate eviction on probe 1 without extra git status retries");
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("createPortalClient respects caller AbortSignal without cutting it short, and confirmSolverResult retries TimeoutError", async () => {
    let fetchCalls = 0;
    const portalRequest = createPortalClient({
      portalUrl: "http://hub.invalid",
      token: "tok",
      defaultTimeoutMs: 40,
      fetchImpl: async (_url: string, init?: RequestInit) => {
        fetchCalls += 1;
        if (fetchCalls === 1) {
          // Wait longer than defaultTimeoutMs (40ms): caller's 60s signal must NOT be aborted by defaultTimeoutMs!
          await new Promise((r) => setTimeout(r, 80));
          assert.equal(init?.signal?.aborted, false, "defaultTimeoutMs must not override caller-supplied signal");
          throw new DOMException("transient timeout", "TimeoutError");
        }
        return new Response(
          JSON.stringify({ ok: true, job: { job_id: "job-confirm-1", status: "completed" } }),
          { status: 200, headers: { "content-type": "application/json" } },
        );
      },
    });

    await confirmSolverResult(portalRequest, "job-confirm-1", { status: "ready" });
    assert.equal(fetchCalls, 2);

    // Without a caller signal, defaultTimeoutMs (40ms) DOES abort hung requests.
    const hungClient = createPortalClient({
      portalUrl: "http://hub.invalid",
      token: "tok",
      defaultTimeoutMs: 40,
      fetchImpl: async (_url: string, init?: RequestInit) =>
        new Promise<Response>((_resolve, reject) => {
          init?.signal?.addEventListener("abort", () => reject(init.signal?.reason), { once: true });
        }),
    });
    await assert.rejects(
      () => hungClient("/api/provisioner/slots/sync", {}),
      (err: unknown) => err instanceof Error && err.name === "TimeoutError",
    );
  });

  it("defaults warm slot idle TTL to 8 hours and parses bounded env overrides cleanly", () => {
    assert.equal(DEFAULT_IDLE_TTL_MS, 8 * 60 * 60 * 1000);
    assert.equal(resolveSlotIdleTtlMs({}), undefined);
    assert.equal(resolveSlotIdleTtlMs({ envIdleTtlS: "14400" }), 14_400_000);
    assert.equal(resolveSlotIdleTtlMs({ envIdleTtlS: "10" }), 60_000);
    assert.equal(resolveSlotIdleTtlMs({ envIdleTtlS: "9999999" }), 7 * 24 * 3600 * 1000);
    assert.equal(resolveSlotIdleTtlMs({ envIdleTtlS: "not-a-number" }), undefined);
    assert.equal(resolveSlotIdleTtlMs({ idleTtlMs: 90_000, envIdleTtlS: "3600" }), 90_000);
  });

  it("defaultExecCommand streams stdout and stderr lines incrementally via onLine without losing trailing partial lines", async () => {
    const streamed: Array<{ stream: string; line: string }> = [];
    const res = await defaultExecCommand(
      process.execPath,
      [
        "-e",
        [
          "process.stdout.write('part1-');",
          "setTimeout(() => {",
          "  process.stdout.write('part2\\nline-two\\ntrailing-no-nl');",
          "  process.stderr.write('err-line-1\\nerr-tail');",
          "}, 15);",
        ].join("\n"),
      ],
      {
        onLine: (line: string, stream: "stdout" | "stderr") => {
          streamed.push({ stream, line });
        },
      },
    );
    assert.equal(res.exitCode, 0);
    assert.deepEqual(
      streamed.filter((entry) => entry.stream === "stdout").map((entry) => entry.line),
      ["part1-part2", "line-two", "trailing-no-nl"],
    );
    assert.deepEqual(
      streamed.filter((entry) => entry.stream === "stderr").map((entry) => entry.line),
      ["err-line-1", "err-tail"],
    );
  });

  it("sanitizeBuildLogLine strips ANSI escapes, keeps latest carriage-return update, and caps overly long lines", () => {
    assert.equal(sanitizeBuildLogLine("\x1b[32mCompiling\x1b[0m fullmag-core"), "Compiling fullmag-core");
    assert.equal(sanitizeBuildLogLine("Progress 10%\rProgress 80%\r"), "Progress 80%");
    assert.equal(sanitizeBuildLogLine("   \r\x1b[0m  "), "");
    const capped = sanitizeBuildLogLine("x".repeat(1200));
    assert.equal(capped.length, 1000);
    assert.ok(capped.endsWith("…"));
  });

  it("startSlotContainerLogTailer tails backend/frontend containers, retries after No such container, throttles pnpm spam, emits heartbeats, and terminates children on stop()", async () => {
    type FakeChild = EventEmitter & {
      stdout: EventEmitter;
      stderr: EventEmitter;
      killedSignals: string[];
      kill: (sig?: string) => boolean;
    };
    const makeFakeChild = (): FakeChild => {
      const child = Object.assign(new EventEmitter(), {
        stdout: new EventEmitter(),
        stderr: new EventEmitter(),
        killedSignals: [] as string[],
        kill(sig = "SIGTERM") {
          child.killedSignals.push(sig);
          child.emit("close", 0);
          return true;
        },
      });
      return child;
    };

    const spawned: Array<{ name: string; child: FakeChild }> = [];
    const logs: Array<{ line: string; stream: string }> = [];
    let fakeNow = Date.parse("2026-12-19T08:00:00.000Z");

    const tailer = startSlotContainerLogTailer({
      composeProject: "fullmag-worktree-valid-slot-2-abc",
      needsUi: true,
      sinceIso: "2026-12-19T08:00:00.000Z",
      pollIntervalMs: 30,
      heartbeatIntervalMs: 60,
      pnpmThrottleMs: 10_000,
      now: () => fakeNow,
      onLog: (line: string, stream = "build") => {
        logs.push({ line, stream });
      },
      spawnImpl: ((_bin: string, args: string[]) => {
        const name = args[args.length - 1] ?? "";
        const child = makeFakeChild();
        spawned.push({ name, child });
        return child;
      }) as unknown as typeof import("node:child_process").spawn,
    });

    try {
      assert.equal(spawned.length, 2);
      const firstBackend = spawned.find((s) => s.name.endsWith("-backend-1"))!.child;
      const firstFrontend = spawned.find((s) => s.name.endsWith("-frontend-1"))!.child;

      // Backend container doesn't exist yet -> daemon error must be suppressed and retried on next poll.
      firstBackend.stderr.emit(
        "data",
        Buffer.from("Error response from daemon: No such container: fullmag-worktree-valid-slot-2-abc-backend-1\n"),
      );
      firstBackend.emit("close", 1);

      // Frontend prints noisy pnpm progress bars (including workspace-prefixed lines) -> second one within 10s must be throttled.
      firstFrontend.stdout.emit("data", Buffer.from("../..                                    | Progress: resolved 749, reused 1, downloaded 0, added 0\n"));
      fakeNow += 2_000;
      firstFrontend.stdout.emit("data", Buffer.from("../..                                    | Progress: resolved 749, reused 2, downloaded 0, added 0\n"));
      firstFrontend.stdout.emit("data", Buffer.from("\x1b[32m▲ Next.js 15.0\x1b[0m\n"));

      // Wait for poll retry to re-attach backend container.
      await new Promise((r) => setTimeout(r, 45));
      const backendAttachments = spawned.filter((s) => s.name.endsWith("-backend-1"));
      assert.ok(backendAttachments.length >= 2, "Expected tailer to retry attaching backend container");
      const activeBackend = backendAttachments[backendAttachments.length - 1]!.child;
      activeBackend.stderr.emit("data", Buffer.from("backend-dev: phase=sync state=start files=13961\n"));
      activeBackend.stderr.emit("data", Buffer.from("   Compiling fullmag-core v0.1.0\n"));

      // Advance fake clock past heartbeat threshold and let heartbeat interval fire.
      fakeNow += 35_000;
      await new Promise((r) => setTimeout(r, 80));

      const lines = logs.map((l) => l.line);
      assert.equal(lines.some((l) => l.includes("No such container")), false);
      assert.ok(lines.includes("[FRONTEND] ../..                                    | Progress: resolved 749, reused 1, downloaded 0, added 0"));
      assert.equal(lines.includes("[FRONTEND] ../..                                    | Progress: resolved 749, reused 2, downloaded 0, added 0"), false);
      assert.ok(lines.includes("[FRONTEND] ▲ Next.js 15.0"));
      assert.ok(lines.includes("[BACKEND] backend-dev: phase=sync state=start files=13961"));
      assert.ok(lines.includes("[BACKEND]    Compiling fullmag-core v0.1.0"));
      assert.ok(lines.some((l) => l.includes("Budowanie i start kontenerów fullmag-worktree-valid-slot-2-abc w toku")));

      tailer.stop();
      assert.ok(activeBackend.killedSignals.includes("SIGTERM"));
      assert.ok(firstFrontend.killedSignals.includes("SIGTERM"));
    } finally {
      tailer.stop();
    }
  });

  it("SlotPoolManager.acquireSlot forwards milestones, launcher onLine output, and container tailer lifecycle (including stop() on failure)", async () => {
    const root = mkdtempSync(path.join(os.tmpdir(), "fmv-slot-logs-"));
    const mainRepo = path.join(root, "fullmag");
    const logs: Array<{ line: string; stream: string }> = [];
    let tailerStarts = 0;
    let tailerStops = 0;
    let failUp = false;

    const pool = new SlotPoolManager({
      mainRepo,
      projectRoot: root,
      nodeId: "eos",
      maxSlots: 2,
      diskProbe: async () => ({ freeBytes: 80 * 1024 ** 3, usedPct: 30 }),
      containerLogTailer: ({ composeProject, onLog }: { composeProject: string; onLog: (line: string, stream?: string) => void }) => {
        tailerStarts += 1;
        onLog(`[BACKEND] tailing ${composeProject}`, "build");
        return {
          markActivity() {},
          stop() {
            tailerStops += 1;
          },
        };
      },
      execCommand: async (_bin: string, args: string[], opts?: { onLine?: (line: string, stream: "stdout" | "stderr") => void }) => {
        if (args.includes("scripts/docker_dev.py")) {
          opts?.onLine?.("Container fullmag-backend Starting", "stderr");
          if (failUp) {
            opts?.onLine?.("Error: compose up failed", "stderr");
            return { exitCode: 1, stdout: "", stderr: "compose up failed" };
          }
          opts?.onLine?.("{\"status\":\"ready\"}", "stdout");
          return { exitCode: 0, stdout: "", stderr: "" };
        }
        return { exitCode: 0, stdout: storageReply(args), stderr: "" };
      },
      checkReadiness: async ({ commitSha, needsUi }: { commitSha: string; needsUi: boolean }) => ({
        cleanGit: true,
        backendCommitSha: commitSha,
        frontendHttpOk: needsUi,
      }),
    });

    try {
      const sha1 = "a".repeat(40);
      await pool.acquireSlot({
        attemptId: "att-log-1",
        commitSha: sha1,
        needsUi: true,
        onLog: (line: string, stream = "build") => logs.push({ line, stream }),
      });
      assert.equal(tailerStarts, 1);
      assert.equal(tailerStops, 1);
      const lines = logs.map((entry) => entry.line);
      assert.ok(lines.some((l) => l.includes("Przygotowywanie nowego slotu valid-slot-1")));
      assert.ok(lines.some((l) => l.includes("Tworzenie worktree valid-slot-1")));
      assert.ok(lines.some((l) => l.includes("Uruchamianie docker_dev.py up dla grupy")));
      assert.ok(lines.some((l) => l.includes("[BACKEND] tailing fullmag-worktree-valid-slot-1")));
      assert.ok(lines.some((l) => l.includes("[LAUNCHER] Container fullmag-backend Starting")));
      assert.ok(lines.some((l) => l.includes("gotowy do uruchomienia testu")));

      // Verify tailer.stop() is ALWAYS called even when docker_dev.py up fails.
      failUp = true;
      await assert.rejects(
        () =>
          pool.acquireSlot({
            attemptId: "att-log-2",
            commitSha: "b".repeat(40),
            needsUi: false,
            onLog: (line: string, stream = "build") => logs.push({ line, stream }),
          }),
        /DOCKER_DEV_UP_FAILED/,
      );
      assert.equal(tailerStarts, 2);
      assert.equal(tailerStops, 2);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });

  it("resetSlotBackendSessions closes stale sessions in authorized backend containers and SlotPoolManager preserves live tailing when passed defaultExecCommand", async () => {
    const calls: Array<{ bin: string; args: string[] }> = [];
    const res = await resetSlotBackendSessions({
      slotId: "valid-slot-2",
      composeProject: slotProject(2),
      execCmd: async (bin: string, args: string[]) => {
        calls.push({ bin, args });
        return { exitCode: 0, stdout: JSON.stringify({ closed: ["session-old-1", "session-old-2"] }), stderr: "" };
      },
    });
    assert.deepEqual(res, { closed: ["session-old-1", "session-old-2"] });
    assert.equal(calls.length, 1);
    assert.equal(calls[0]?.bin, "docker");
    assert.equal(calls[0]?.args[0], "exec");
    assert.equal(calls[0]?.args[1], `${slotProject(2)}-backend-1`);
    assert.ok(calls[0]?.args.some((a) => a.includes("/v2/sessions") && a.includes("purge_files=true")));

    await assert.rejects(
      () =>
        resetSlotBackendSessions({
          slotId: "valid-slot-2",
          composeProject: "evil-container;rm -rf /",
          execCmd: async () => ({ exitCode: 0, stdout: "{}", stderr: "" }),
        }),
      /nieautoryzowaną nazwę kontenera/i,
    );

    await assert.rejects(
      () =>
        resetSlotBackendSessions({
          slotId: "valid-slot-2",
          composeProject: slotProject(2),
          execCmd: async () => ({ exitCode: 2, stdout: "", stderr: "DELETE /v2/sessions/s1 failed with HTTP 500" }),
        }),
      /HTTP 500/,
    );

    const root = mkdtempSync(path.join(os.tmpdir(), "fmv-slot-default-exec-"));
    try {
      const mainRepo = path.join(root, "fullmag");
      const prodPool = new SlotPoolManager({
        mainRepo,
        projectRoot: root,
        nodeId: "eos",
        execCommand: defaultExecCommand,
      });
      assert.equal(prodPool.hasCustomExecCommand, false);

      let resetAttempts = 0;
      const fallbackPool = new SlotPoolManager({
        mainRepo,
        projectRoot: root,
        nodeId: "eos",
        maxSlots: 2,
        diskProbe: async () => ({ freeBytes: 80 * 1024 ** 3, usedPct: 30 }),
        execCommand: async (_bin: string, args: string[]) => ({ exitCode: 0, stdout: storageReply(args), stderr: "" }),
        checkReadiness: async ({ commitSha, needsUi }: { commitSha: string; needsUi: boolean }) => ({
          cleanGit: true,
          backendCommitSha: commitSha,
          frontendHttpOk: needsUi,
        }),
        resetSession: async () => {
          resetAttempts += 1;
          if (resetAttempts === 2) {
            throw new Error("stale session refused delete");
          }
        },
      });
      assert.equal(fallbackPool.hasCustomExecCommand, true);
      const sha = "c".repeat(40);
      await fallbackPool.acquireSlot({ attemptId: "att-r1", commitSha: sha, needsUi: true });
      await fallbackPool.releaseSlot({ slotId: "valid-slot-1", attemptId: "att-r1" });
      assert.equal(resetAttempts, 1);

      // Next warm reuse triggers resetAttempts === 2 (throws) -> evicts broken warm slot and prepares fresh slot cleanly!
      const lease2 = await fallbackPool.acquireSlot({ attemptId: "att-r2", commitSha: sha, needsUi: true });
      assert.equal(lease2.reusedWarmSlot, false);
      assert.equal(resetAttempts, 2);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });
});

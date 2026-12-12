import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { describe, it } from "node:test";

import type { ProvisionSlotRecord, ProvisionSlotState } from "@testlab/contracts";
import { TestLabStore } from "@testlab/orchestration";
import {
  SlotPoolManager,
  defaultDiskProbe,
  parseDfPkOutput,
} from "../../../adapters/fullmag-provisioner/slot-pool.mjs";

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
        return { exitCode: 0, stdout: "", stderr: "" };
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
      assert.equal(lease1.composeProject, "fullmag-worktree-valid-slot-1");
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
        commands.some((c) => c.includes("--force")),
        false,
        "git worktree remove --force is strictly forbidden",
      );
      await pool.releaseSlot({ slotId: "valid-slot-1", attemptId: "att-4" });

      // 4. Disk pressure < 20 GiB triggers WARM_IDLE eviction + trim-cache --apply and fails closed with DISK_PRESSURE_ABORT if still < 20 GiB
      freeBytes = 12 * 1024 ** 3;
      await assert.rejects(
        () => pool.acquireSlot({ attemptId: "att-low-disk", commitSha: "4".repeat(40), needsUi: false }),
        /DISK_PRESSURE_ABORT/,
      );
      assert.ok(
        commands.some((c) => c.includes("scripts/worktree_lifecycle.py") && c.includes("trim-cache") && c.includes("--apply")),
      );
      // Both previously warm_idle slots were evicted cleanly to empty
      for (const s of pool.listSlots()) {
        assert.equal(s.state, "empty");
      }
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
      execCommand: async () => ({ exitCode: 0, stdout: "", stderr: "" }),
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
        return { exitCode: 0, stdout: "", stderr: "" };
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

  it("evicts dirty or forceEvict slots during releaseSlot and recovers when trim-cache lowers usedPct below 90%", async () => {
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
        if (args.includes("scripts/worktree_lifecycle.py") && args.includes("trim-cache") && args.includes("--apply")) {
          usedPct = 70;
          freeBytes = 35 * 1024 ** 3;
        }
        return { exitCode: 0, stdout: "", stderr: "" };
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

      // High usedPct (>= 90%) triggers eviction of warm_idle + trim-cache --apply; once usedPct drops to 70%, acquire succeeds!
      usedPct = 92;
      const recovered = await pool.acquireSlot({ attemptId: "att-r3", commitSha: sha2, needsUi: false });
      assert.equal(recovered.slotId, "valid-slot-1");
      const forceReleased = await pool.releaseSlot({
        slotId: "valid-slot-1",
        attemptId: "att-r3",
        forceEvict: true,
      });
      assert.equal(forceReleased.state, "empty");
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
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
      execCommand: async () => ({ exitCode: 0, stdout: "", stderr: "" }),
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
      execCommand: async () => {
        await new Promise((r) => setTimeout(r, 5));
        return { exitCode: 0, stdout: "", stderr: "" };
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

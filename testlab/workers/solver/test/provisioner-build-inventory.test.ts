import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import type { AddressInfo } from "node:net";
import os from "node:os";
import path from "node:path";
import { describe, it } from "node:test";

import { createPortalServer } from "@testlab/api";
import { TestLabStore } from "@testlab/orchestration";
import {
  DEFAULT_MAX_BUILT_VERSIONS,
  HELPER_LABEL,
  SCAN_BACKOFF_BASE_MS,
  SHARED_STORAGE_SCHEMA,
  createInventoryScanState,
  defaultBuildExecCommand,
  findRunningValidSlotBackendContainer,
  inspectSharedVolumes,
  resolveSharedStorageContext,
  runPostBuildCleanup,
  scanBuiltPackages,
  sweepNeverStartedHelpers,
} from "../../../adapters/fullmag-provisioner/build-inventory.mjs";
import { RefcountedNetworkRegistry } from "../../../adapters/fullmag-provisioner/network-attachments.mjs";
import { runConcurrentProvisionerLoops } from "../../../adapters/fullmag-provisioner/server.mjs";
import { SlotPoolManager } from "../../../adapters/fullmag-provisioner/slot-pool.mjs";

const STORAGE_CTX = {
  projectId: "fullmag-testproj",
  volumes: {
    packages: "fullmag-shared-packages-v1-abc123",
    cargo: "fullmag-shared-cargo-v1-abc123",
    pnpm: "fullmag-shared-pnpm-v1-abc123",
  },
  activeCudaArchitectures: "75-real;86-real",
};

function validPackagesVolumeInspect() {
  return JSON.stringify([
    {
      Name: STORAGE_CTX.volumes.packages,
      Driver: "local",
      Scope: "local",
      Options: null,
      Mountpoint: `/var/lib/docker/volumes/${STORAGE_CTX.volumes.packages}/_data`,
      Labels: {
        "com.fullmag.shared-build-storage.schema": SHARED_STORAGE_SCHEMA,
        "com.fullmag.shared-build-storage.volume-role": "packages",
        "com.fullmag.shared-build-storage.project-id": STORAGE_CTX.projectId,
      },
    },
  ]);
}

describe("Provisioner build-inventory scanner and safe post-build cleanup", () => {
  it("resolves shared volume names via fullmag_storage.resolve_layout + docker_backend_volume_cache._safe_project_id", async () => {
    const tmpRepo = mkdtempSync(path.join(os.tmpdir(), "fmv-shared-ctx-"));
    try {
      mkdirSync(path.join(tmpRepo, "scripts"), { recursive: true });
      writeFileSync(path.join(tmpRepo, "scripts", "docker_shared_build_storage.py"), "# stub\n");
      let capturedPy = "";
      const ctx = await resolveSharedStorageContext({
        mainRepo: tmpRepo,
        execCommand: async (bin: string, args: string[]) => {
          assert.equal(bin, "python3");
          capturedPy = args[2] ?? "";
          return {
            exitCode: 0,
            stdout: JSON.stringify({
              project_id: "7f25b1c3cf73d4bc",
              volumes: {
                packages: "fullmag-shared-packages-v1-8b637d37dc1e72321eda6364",
                cargo: "fullmag-shared-cargo-v1-8b637d37dc1e72321eda6364",
                pnpm: "fullmag-shared-pnpm-v1-8b637d37dc1e72321eda6364",
              },
              active_cuda_architectures: "75-real;86-real",
            }),
            stderr: "",
          };
        },
      });
      assert.ok(capturedPy.includes("fullmag_storage"), "must resolve layout via fullmag_storage");
      assert.ok(
        capturedPy.includes("docker_backend_volume_cache"),
        "must derive cache_project_id via docker_backend_volume_cache._safe_project_id",
      );
      assert.ok(
        !capturedPy.includes("docker_compose_identity"),
        "must NOT derive shared volumes from worktree compose_source_identity",
      );
      assert.equal(ctx.projectId, "7f25b1c3cf73d4bc");
      assert.equal(ctx.volumes.packages, "fullmag-shared-packages-v1-8b637d37dc1e72321eda6364");
    } finally {
      rmSync(tmpRepo, { recursive: true, force: true });
    }
  });

  it("fails closed without docker run --mount when shared-packages volume is absent or lacks exact labels", async () => {
    const dockerRunCalls: string[][] = [];
    const execCommand = async (bin: string, args: string[]) => {
      if (bin === "docker" && args[0] === "run") {
        dockerRunCalls.push(args);
      }
      if (bin === "docker" && args[0] === "volume" && args[1] === "ls") {
        return { exitCode: 0, stdout: "fullmag-shared-cargo-v1-abc123\n", stderr: "" };
      }
      return { exitCode: 0, stdout: "", stderr: "" };
    };

    const checked = await inspectSharedVolumes({ storageContext: STORAGE_CTX, execCommand });
    assert.equal(checked.packagesVolumeValid, false);

    const inv = await scanBuiltPackages({
      mainRepo: "/repo/fullmag",
      nodeId: "eos",
      slots: [],
      storageContext: STORAGE_CTX,
      execCommand,
      diskProbe: async () => ({ freeBytes: 500 * 1024 ** 3, usedPct: 20 }),
    });
    assert.equal(inv.packages.length, 0);
    assert.equal(dockerRunCalls.length, 0, "must NEVER run docker run --mount when volume is absent");
    assert.equal(inv.shared_volumes.find((v) => v.role === "packages")?.present, false);
    assert.equal(inv.shared_volumes.find((v) => v.role === "cargo")?.present, true);

    // Reject local volume with bind Options or Windows/DrvFs mountpoint (Finding #5)
    for (const badDoc of [
      {
        Name: STORAGE_CTX.volumes.packages,
        Driver: "local",
        Scope: "local",
        Options: { type: "none", o: "bind", device: "/tmp/evil" },
        Mountpoint: `/var/lib/docker/volumes/${STORAGE_CTX.volumes.packages}/_data`,
        Labels: {
          "com.fullmag.shared-build-storage.schema": SHARED_STORAGE_SCHEMA,
          "com.fullmag.shared-build-storage.volume-role": "packages",
          "com.fullmag.shared-build-storage.project-id": STORAGE_CTX.projectId,
        },
      },
      {
        Name: STORAGE_CTX.volumes.packages,
        Driver: "local",
        Scope: "local",
        Options: null,
        Mountpoint: "/mnt/c/Users/dev/docker-vol",
        Labels: {
          "com.fullmag.shared-build-storage.schema": SHARED_STORAGE_SCHEMA,
          "com.fullmag.shared-build-storage.volume-role": "packages",
          "com.fullmag.shared-build-storage.project-id": STORAGE_CTX.projectId,
        },
      },
    ]) {
      const badCheck = await inspectSharedVolumes({
        storageContext: STORAGE_CTX,
        execCommand: async (bin: string, args: string[]) => {
          if (bin === "docker" && args[0] === "volume" && args[1] === "ls") {
            return { exitCode: 0, stdout: `${STORAGE_CTX.volumes.packages}\n`, stderr: "" };
          }
          if (bin === "docker" && args[0] === "volume" && args[1] === "inspect") {
            return { exitCode: 0, stdout: JSON.stringify([badDoc]), stderr: "" };
          }
          return { exitCode: 0, stdout: "", stderr: "" };
        },
      });
      assert.equal(badCheck.packagesVolumeValid, false);
    }

    // Never docker exec into a leased benchmark container (Finding #4)
    const leasedSlotBackend = await findRunningValidSlotBackendContainer({
      slots: [
        {
          slot_id: "valid-slot-1",
          compose_project: "fullmag-worktree-valid-slot-1-0123456789abcdef",
          state: "leased",
        },
      ],
      execCommand: async (bin: string, args: string[]) => {
        if (bin === "docker" && args[0] === "ps") {
          return {
            exitCode: 0,
            stdout: "fullmag-worktree-valid-slot-1-0123456789abcdef-backend-1\n",
            stderr: "",
          };
        }
        return { exitCode: 0, stdout: "", stderr: "" };
      },
    });
    assert.equal(leasedSlotBackend, null);
  });

  it("scans valid-slot backend RO fast path (ignoring fullmag-master) and marks dirty or mismatched CUDA incompatible", async () => {
    const execCalls: string[][] = [];
    const shaA = "a".repeat(40);
    const shaB = "b".repeat(40);
    const shaC = "c".repeat(40);

    const execCommand = async (bin: string, args: string[]) => {
      execCalls.push([bin, ...args]);
      if (bin === "docker" && args[0] === "volume" && args[1] === "ls") {
        return {
          exitCode: 0,
          stdout: `${STORAGE_CTX.volumes.packages}\n${STORAGE_CTX.volumes.cargo}\n${STORAGE_CTX.volumes.pnpm}\n`,
          stderr: "",
        };
      }
      if (bin === "docker" && args[0] === "volume" && args[1] === "inspect") {
        return { exitCode: 0, stdout: validPackagesVolumeInspect(), stderr: "" };
      }
      if (bin === "docker" && args[0] === "ps") {
        return {
          exitCode: 0,
          stdout:
            "fullmag-master-backend-1\nfullmag-worktree-valid-slot-1-0123456789abcdef-backend-1\n",
          stderr: "",
        };
      }
      if (bin === "docker" && args[0] === "exec") {
        assert.equal(
          args[1],
          "fullmag-worktree-valid-slot-1-0123456789abcdef-backend-1",
          "must only exec allowlisted valid-slot container, never fullmag-master-backend-1",
        );
        return {
          exitCode: 0,
          stdout: JSON.stringify({
            packages: [
              {
                package_key: "1".repeat(64),
                commit_sha: shaA,
                runtime_source_digest: "9".repeat(64),
                source_dirty: false,
                build_mode: "cuda-fem-gpu",
                cuda_architectures: "75-real;86-real",
                size_bytes: 6_100_000_000,
                built_at: "2026-12-19T07:00:00Z",
              },
              {
                package_key: "2".repeat(64),
                commit_sha: shaB,
                runtime_source_digest: "8".repeat(64),
                source_dirty: false,
                build_mode: "cuda-fem-gpu",
                cuda_architectures: "86-real",
                size_bytes: 6_050_000_000,
                built_at: "2026-12-19T06:00:00Z",
              },
              {
                package_key: "3".repeat(64),
                commit_sha: shaC,
                runtime_source_digest: "7".repeat(64),
                source_dirty: true,
                build_mode: "cuda-fem-gpu",
                cuda_architectures: "75-real;86-real",
                size_bytes: 6_000_000_000,
                built_at: "2026-12-19T05:00:00Z",
              },
            ],
          }),
          stderr: "",
        };
      }
      if (bin === "git") {
        const sha = args[args.length - 1]!;
        return { exitCode: 0, stdout: `2026-12-19T06:30:00Z\x1fcommit ${sha.slice(0, 8)}\n`, stderr: "" };
      }
      return { exitCode: 0, stdout: "", stderr: "" };
    };

    const inv = await scanBuiltPackages({
      mainRepo: "/repo/fullmag",
      nodeId: "eos",
      slots: [],
      storageContext: STORAGE_CTX,
      execCommand,
      diskProbe: async () => ({ freeBytes: 880 * 1024 ** 3, usedPct: 7 }),
    });

    assert.equal(inv.packages.length, 3);
    assert.equal(inv.packages[0]?.commit_sha, shaA);
    assert.equal(inv.packages[0]?.compatible_with_node, true);
    assert.equal(inv.packages[0]?.commit_title, `commit ${shaA.slice(0, 8)}`);
    assert.equal(inv.packages[1]?.commit_sha, shaB);
    assert.equal(inv.packages[1]?.compatible_with_node, false, "mismatched CUDA arch must be incompatible");
    assert.equal(inv.packages[2]?.commit_sha, shaC);
    assert.equal(inv.packages[2]?.source_dirty, true);
    assert.equal(inv.packages[2]?.compatible_with_node, false, "dirty package must be incompatible");
  });

  it("runs hardened fallback Store.collect(max=3), retries StoreBusy, trims cache, and removes ONLY unused non-preparing valid-slot-* image tags", async () => {
    const removedImages: string[] = [];
    const dockerRunArgs: string[][] = [];
    let collectAttempts = 0;

    const execCommand = async (bin: string, args: string[]) => {
      if (bin === "docker" && args[0] === "volume" && args[1] === "ls") {
        return {
          exitCode: 0,
          stdout: `${STORAGE_CTX.volumes.packages}\n${STORAGE_CTX.volumes.cargo}\n${STORAGE_CTX.volumes.pnpm}\n`,
          stderr: "",
        };
      }
      if (bin === "docker" && args[0] === "volume" && args[1] === "inspect") {
        return { exitCode: 0, stdout: validPackagesVolumeInspect(), stderr: "" };
      }
      if (bin === "docker" && args[0] === "image" && args[1] === "ls") {
        if (args.includes("{{.Repository}}:{{.Tag}}\t{{.CreatedAt}}")) {
          return {
            exitCode: 0,
            stdout: "fullmag/development-backend:inputs-aaaa1111\t2026-12-19 07:00:00 +0000 UTC\n",
            stderr: "",
          };
        }
        return {
          exitCode: 0,
          stdout: [
            // Active container image -> MUST KEEP
            "sha256:1111111111111111111111111111111111111111111111111111111111111111\tfullmag/fullmag-worktree-valid-slot-1-0123456789abcdef-base:sha-active",
            // Preparing slot image -> MUST KEEP
            "sha256:2222222222222222222222222222222222222222222222222222222222222222\tfullmag/fullmag-worktree-valid-slot-2-fedcba9876543210-base:sha-prep",
            // Foreign developer worktree image -> MUST KEEP
            "sha256:3333333333333333333333333333333333333333333333333333333333333333\tfullmag/fullmag-worktree-dev-feature-abcdef0123456789-base:sha-foreign",
            // Unused old valid-slot-4 image -> MUST REMOVE
            "sha256:4444444444444444444444444444444444444444444444444444444444444444\tfullmag/fullmag-worktree-valid-slot-4-2b09bda1c244646a-base:sha-old",
          ].join("\n"),
          stderr: "",
        };
      }
      if (bin === "docker" && args[0] === "run") {
        dockerRunArgs.push(args);
        if (args.includes("3") && args.includes(String(24 * 1024 ** 3))) {
          collectAttempts += 1;
          if (collectAttempts === 1) {
            return { exitCode: 75, stdout: JSON.stringify({ state: "deferred-busy", evicted: [] }), stderr: "" };
          }
          return {
            exitCode: 0,
            stdout: JSON.stringify({ state: "succeeded", evicted: ["9".repeat(64)], cache_logical_bytes: 18e9 }),
            stderr: "",
          };
        }
        // Fallback RO scan
        return { exitCode: 0, stdout: JSON.stringify({ packages: [] }), stderr: "" };
      }
      if (bin === "python3" && args.includes("trim-cache")) {
        return {
          exitCode: 0,
          stdout: JSON.stringify({
            removed_dev_tags: ["fullmag/development-backend:inputs-old99"],
            buildkit_prune_summary: "Total: 2.5GB",
            errors: [],
          }),
          stderr: "",
        };
      }
      if (bin === "docker" && args[0] === "ps" && args[1] === "-aq") {
        return { exitCode: 0, stdout: "cid1\n", stderr: "" };
      }
      if (bin === "docker" && args[0] === "ps") {
        return { exitCode: 0, stdout: "", stderr: "" };
      }
      if (bin === "docker" && args[0] === "inspect") {
        return {
          exitCode: 0,
          stdout: "sha256:1111111111111111111111111111111111111111111111111111111111111111\n",
          stderr: "",
        };
      }
      if (bin === "docker" && args[0] === "image" && args[1] === "rm") {
        assert.ok(!args.includes("--force") && !args.includes("-f"), "must NEVER pass --force to docker image rm");
        removedImages.push(args[2]!);
        return { exitCode: 0, stdout: "", stderr: "" };
      }
      return { exitCode: 0, stdout: "", stderr: "" };
    };

    // Simulate slot-2 starting a fresh build DURING Step 2 (stale initial snapshot must not delete its image!)
    let currentSlots: Array<{ slot_id: string; compose_project: string; state: string }> = [
      {
        slot_id: "valid-slot-2",
        compose_project: "fullmag-worktree-valid-slot-2-fedcba9876543210",
        state: "empty",
      },
    ];
    const wrappedExecCommand = async (bin: string, args: string[]) => {
      if (bin === "python3" && args.includes("trim-cache")) {
        currentSlots = [
          {
            slot_id: "valid-slot-2",
            compose_project: "fullmag-worktree-valid-slot-2-fedcba9876543210",
            state: "preparing",
          },
        ];
      }
      return execCommand(bin, args);
    };

    const { report } = await runPostBuildCleanup({
      mainRepo: "/repo/fullmag",
      nodeId: "eos",
      slots: currentSlots,
      getSlots: () => currentSlots,
      trigger: "post_build",
      maxBuiltVersions: DEFAULT_MAX_BUILT_VERSIONS,
      storageContext: STORAGE_CTX,
      execCommand: wrappedExecCommand,
      diskProbe: async () => ({ freeBytes: 890 * 1024 ** 3, usedPct: 7 }),
      sleep: async () => {},
      retryDelaysMs: [1],
    });

    assert.equal(report.status, "succeeded");
    assert.equal(collectAttempts, 2, "must retry once after StoreBusy (exit 75)");
    assert.deepEqual(report.evicted_package_keys, ["9".repeat(64)]);
    assert.deepEqual(report.removed_dev_tags, ["fullmag/development-backend:inputs-old99"]);
    assert.deepEqual(removedImages, [
      "fullmag/fullmag-worktree-valid-slot-4-2b09bda1c244646a-base:sha-old",
    ]);
    assert.ok(
      dockerRunArgs.some(
        (a) =>
          a.includes("--network") &&
          a.includes("none") &&
          a.includes("--read-only") &&
          a.includes("--cap-drop") &&
          a.includes("ALL") &&
          a.some((arg) => arg.includes("volume-nocopy")),
      ),
      "fallback docker run container must be hardened and pass volume-nocopy",
    );
  });

  it("triggers onPostBuildCleanupNeeded ONLY after a fresh build settles to warm_idle (never on warm slot reuse)", async () => {
    const root = mkdtempSync(path.join(os.tmpdir(), "fmv-slot-postclean-"));
    const mainRepo = path.join(root, "fullmag");
    const triggered: Array<{ slotId: string; reason: string }> = [];

    const pool = new SlotPoolManager({
      mainRepo,
      projectRoot: root,
      nodeId: "eos",
      maxSlots: 2,
      diskProbe: async () => ({ freeBytes: 100 * 1024 ** 3, usedPct: 30 }),
      execCommand: async (_bin: string, args: string[]) => {
        if (args.includes("scripts/fullmag_storage.py") && args.includes("register")) {
          const repo = args[args.indexOf("--repo-root") + 1]!;
          const slot = path.basename(repo);
          return {
            exitCode: 0,
            stdout: JSON.stringify({
              repo_root: repo,
              worktree_id: `${slot}-0123456789abcdef`,
              owner: "fullmagvalid",
              task_id: slot,
              state: "active",
            }),
            stderr: "",
          };
        }
        return { exitCode: 0, stdout: "", stderr: "" };
      },
      checkReadiness: async ({ commitSha, needsUi }: { commitSha: string; needsUi: boolean }) => ({
        cleanGit: true,
        backendCommitSha: commitSha,
        frontendHttpOk: needsUi,
      }),
      onPostBuildCleanupNeeded: (info: { slotId: string; reason: string }) => {
        triggered.push({ slotId: info.slotId, reason: info.reason });
      },
    });

    try {
      const sha = "a".repeat(40);
      // 1. Fresh build -> leased (cleanup NOT triggered yet while attempt runs!)
      const first = await pool.acquireSlot({ attemptId: "att_1", commitSha: sha, needsUi: true });
      assert.equal(first.reusedWarmSlot, false);
      assert.equal(triggered.length, 0, "must not run post-build cleanup while first attempt is leased");

      // 2. Release -> warm_idle (cleanup triggers ONCE!)
      await pool.releaseSlot({ slotId: first.slotId, attemptId: "att_1" });
      assert.equal(triggered.length, 1);
      assert.equal(triggered[0]?.reason, "warm_idle_after_fresh_build");

      // 3. Second attempt reuses warm slot -> release MUST NOT trigger cleanup again
      const second = await pool.acquireSlot({ attemptId: "att_2", commitSha: sha, needsUi: true });
      assert.equal(second.reusedWarmSlot, true);
      await pool.releaseSlot({ slotId: second.slotId, attemptId: "att_2" });
      assert.equal(triggered.length, 1, "warm slot reuse must not re-trigger post-build cleanup");
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });

  it("handles manual evict_slot and cleanup_build_cache jobs on the provisioner cleanup lane end-to-end", async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-prov-cleanup-lane-"));
    const store = new TestLabStore({ dbPath: ":memory:", artifactsDir: dir });
    const server = createPortalServer({ store, provisionerToken: "prov-tok" });
    await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
    const base = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;

    const ac = new AbortController();
    const evictedSlots: string[] = [];

    const fakeSlotPool = {
      maxSlots: 2,
      onSlotChange: null as ((s: unknown) => Promise<void> | void) | null,
      onPostBuildCleanupNeeded: null as ((i: unknown) => Promise<void> | void) | null,
      reconcileOnStartup: async () => [],
      reapExpiredIdleSlots: async () => [],
      listSlots: () => [
        {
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
          updated_at: new Date().toISOString(),
        },
      ],
      getSlot: (id: string) =>
        id === "valid-slot-1" || id === "valid-slot-2"
          ? {
              node_id: "eos",
              slot_id: id,
              compose_project: `fullmag-worktree-${id}-0123456789abcdef`,
              state: "warm_idle",
              current_commit_sha: "a".repeat(40),
              frontend_ready: true,
              leased_attempt_id: null,
              leased_recorder_session_id: null,
              free_disk_bytes: 800 * 1024 ** 3,
              block_reason: null,
              updated_at: new Date().toISOString(),
            }
          : null,
      evictSlot: async (slotId: string) => {
        evictedSlots.push(slotId);
        if (slotId === "valid-slot-2") {
          return {
            slot_id: slotId,
            state: "quarantined_blocked",
            block_reason: "dirty worktree blocked close without --force",
          };
        }
        return { slot_id: slotId, state: "empty" };
      },
    };

    const netReg = new RefcountedNetworkRegistry({
      stateFile: path.join(dir, "net.json"),
      execCommand: async () => ({ exitCode: 0, stdout: "", stderr: "" }),
    });

    const loopPromise = runConcurrentProvisionerLoops({
      portalUrl: base,
      token: "prov-tok",
      nodeId: "eos",
      mainRepo: dir,
      slotPool: fakeSlotPool,
      networkRegistry: netReg,
      enableBuildInventory: false,
      waitMs: 50,
      pollIdleMs: 25,
      signal: ac.signal,
      execCommand: async (bin: string, args: string[]) => {
        if (bin === "python3" && args.includes("trim-cache")) {
          return { exitCode: 0, stdout: JSON.stringify({ removed_dev_tags: [], errors: [] }), stderr: "" };
        }
        if (bin === "docker" && args[0] === "ps") return { exitCode: 0, stdout: "", stderr: "" };
        if (bin === "docker" && args[0] === "image") return { exitCode: 0, stdout: "", stderr: "" };
        return { exitCode: 1, stdout: "", stderr: "unavailable" };
      },
    });

    try {
      const evictJob = store.enqueueProvisionJob({
        node_id: "eos",
        lane: "cleanup",
        priority: 90,
        slot_id: "valid-slot-1",
        payload: { mode: "cleanup", action: "evict_slot", slot_id: "valid-slot-1" },
      });
      const blockedEvictJob = store.enqueueProvisionJob({
        node_id: "eos",
        lane: "cleanup",
        priority: 85,
        slot_id: "valid-slot-2",
        payload: { mode: "cleanup", action: "evict_slot", slot_id: "valid-slot-2" },
      });
      const cleanupJob = store.enqueueProvisionJob({
        node_id: "eos",
        lane: "cleanup",
        priority: 80,
        payload: { mode: "cleanup", action: "cleanup_build_cache", max_built_versions: 3 },
      });

      const deadline = Date.now() + 5_000;
      while (Date.now() < deadline) {
        const j1 = store.getProvisionJob(evictJob.job_id);
        const j2 = store.getProvisionJob(cleanupJob.job_id);
        const j3 = store.getProvisionJob(blockedEvictJob.job_id);
        if (j1?.status === "completed" && j2?.status === "completed" && j3?.status === "failed") break;
        await new Promise((r) => setTimeout(r, 40));
      }

      assert.equal(store.getProvisionJob(evictJob.job_id)?.status, "completed");
      assert.equal(store.getProvisionJob(blockedEvictJob.job_id)?.status, "failed");
      assert.match(store.getProvisionJob(blockedEvictJob.job_id)?.error_detail ?? "", /dirty worktree/);
      assert.deepEqual(evictedSlots.sort(), ["valid-slot-1", "valid-slot-2"]);
      assert.equal(store.getProvisionJob(cleanupJob.job_id)?.status, "completed");
    } finally {
      ac.abort();
      await loopPromise.catch(() => {});
      server.closeAllConnections();
      await new Promise<void>((resolve) => server.close(() => resolve()));
      store.close();
      rmSync(dir, { recursive: true, force: true });
    }
  });
});

interface FakeContainer {
  name: string;
  status: "created" | "running";
  doc: Record<string, any>;
}

/** In-memory Docker daemon without a running slot backend, so every scan uses the helper container. */
function createFakeDocker({ now = () => Date.now() } = {}) {
  const containers = new Map<string, FakeContainer>();
  const calls: string[][] = [];
  let nextId = 1;

  const add = (name: string, runArgs: string[], status: FakeContainer["status"] = "created") => {
    const id = (nextId++).toString(16).padStart(64, "0");
    const option = (flag: string) => runArgs[runArgs.indexOf(flag) + 1]!;
    const labels: Record<string, string> = { "org.fullmag.runtime": "docker-all-gpu-v1" };
    if (runArgs.includes("--label")) {
      const [key = "", value = ""] = option("--label").split("=");
      labels[key] = value;
    }
    containers.set(id, {
      name,
      status,
      doc: {
        Id: id,
        Created: new Date(now()).toISOString(),
        State: { Status: status, StartedAt: "0001-01-01T00:00:00Z" },
        HostConfig: { AutoRemove: runArgs.includes("--rm") },
        Config: {
          Labels: labels,
          User: option("--user"),
          Entrypoint: [option("--entrypoint")],
          Cmd: runArgs.slice(runArgs.indexOf("-B")),
        },
        Mounts: [
          { Type: "volume", Name: /src=([^,]+)/.exec(option("--mount"))![1], Destination: "/opt/fullmag/shared-backend" },
        ],
      },
    });
    return id;
  };

  const ok = (stdout = "") => ({ exitCode: 0, stdout, stderr: "" });
  const docker = {
    containers,
    calls,
    add,
    names: () => [...containers.values()].map((c) => c.name),
    runs: () => calls.filter((c) => c[0] === "run"),
    onRun: async (args: string[]) => {
      add(args[args.indexOf("--name") + 1]!, args);
      return { exitCode: 124, stdout: "", stderr: "" };
    },
    execCommand: async (bin: string, args: string[], _opts?: Record<string, unknown>) => {
      if (bin !== "docker") return ok();
      calls.push(args);
      if (args[0] === "volume" && args[1] === "ls") return ok(`${STORAGE_CTX.volumes.packages}\n`);
      if (args[0] === "volume" && args[1] === "inspect") return ok(validPackagesVolumeInspect());
      if (args[0] === "image") return ok("fullmag/development-backend:inputs-aaaa1111\t2026-12-19\n");
      if (args[0] === "ps" && args.includes("status=created")) {
        return ok([...containers].filter(([, c]) => c.status === "created").map(([id]) => id).join("\n"));
      }
      if (args[0] === "container" && args[1] === "inspect") {
        assert.equal(args.length, 3, "containers must be inspected one at a time");
        return ok(JSON.stringify([containers.get(args[2]!)!.doc]));
      }
      if (args[0] === "run") return docker.onRun(args);
      if (args[0] === "rm") {
        const force = args.includes("--force");
        const target = args.at(-1)!;
        const hit = [...containers].find(([id, c]) => id === target || c.name === target);
        if (!hit) {
          return force ? ok() : { exitCode: 1, stdout: "", stderr: `Error: No such container: ${target}` };
        }
        if (hit[1].status === "running" && !force) {
          return { exitCode: 1, stdout: "", stderr: "cannot remove container: container is running" };
        }
        containers.delete(hit[0]);
        return ok(`${target}\n`);
      }
      return ok();
    },
  };
  return docker;
}

type FakeDocker = ReturnType<typeof createFakeDocker>;

function scanWith(docker: FakeDocker, extra: Record<string, unknown> = {}) {
  return scanBuiltPackages({
    mainRepo: "/repo/fullmag",
    nodeId: "eos",
    slots: [],
    storageContext: STORAGE_CTX,
    execCommand: docker.execCommand,
    diskProbe: async () => ({ freeBytes: 500 * 1024 ** 3, usedPct: 20 }),
    sleep: async () => {},
    ...extra,
  });
}

/** Captures the exact `docker run` arguments of a real scan helper. */
async function captureScanRunArgs() {
  const docker = createFakeDocker();
  await scanWith(docker);
  return docker.runs()[0]!;
}

const PACKAGE = {
  package_key: "1".repeat(64),
  commit_sha: "a".repeat(40),
  source_dirty: false,
  cuda_architectures: "75-real;86-real",
  size_bytes: 1,
  built_at: "2026-12-19T07:00:00Z",
};

describe("Provisioner helper container lifecycle", () => {
  it("removes exactly its own container when the scan client times out", async () => {
    const docker = createFakeDocker();
    const runArgs = await captureScanRunArgs();
    docker.add("fullmagvalid-inventory-scan-someone-else", runArgs);
    docker.add("fullmag-master-backend-1", runArgs, "running");

    await scanWith(docker);

    const [run] = docker.runs();
    const name = run![run!.indexOf("--name") + 1]!;
    assert.match(name, /^fullmagvalid-inventory-scan-[0-9a-f-]{36}$/);
    assert.deepEqual(docker.calls.filter((c) => c[0] === "rm"), [["rm", "--force", name]]);
    assert.deepEqual(docker.names(), ["fullmagvalid-inventory-scan-someone-else", "fullmag-master-backend-1"]);
  });

  it("retries removal when the daemon creates the container after the client died", async () => {
    const docker = createFakeDocker();
    let lateArgs: string[] = [];
    docker.onRun = async (args) => {
      lateArgs = args;
      return { exitCode: 124, stdout: "", stderr: "" };
    };
    let sleeps = 0;
    await scanWith(docker, {
      sleep: async () => {
        sleeps += 1;
        if (sleeps === 1) docker.add(lateArgs[lateArgs.indexOf("--name") + 1]!, lateArgs);
      },
    });
    assert.equal(sleeps, 1);
    assert.deepEqual(docker.names(), []);
  });

  it("keeps the process alive while waiting to retry a removal", async () => {
    const docker = createFakeDocker();
    docker.onRun = async () => ({ exitCode: 124, stdout: "", stderr: "" });
    let refdTimers = 0;
    await scanWith(docker, {
      sleep: undefined,
      execCommand: async (bin: string, args: string[]) => {
        if (args[0] === "rm") {
          setImmediate(() => {
            refdTimers += process.getActiveResourcesInfo().filter((r) => r === "Timeout").length;
          });
          if (docker.calls.filter((c) => c[0] === "rm").length === 1) {
            docker.add(args.at(-1)!, docker.runs()[0]!);
          }
        }
        return docker.execCommand(bin, args);
      },
    });
    assert.ok(refdTimers > 0);
    assert.deepEqual(docker.names(), []);
  });

  it("removes its container when the client fails and when it throws", async () => {
    for (const fail of [
      async () => ({ exitCode: 125, stdout: "", stderr: "daemon error" }),
      async () => {
        throw new Error("spawn failed");
      },
    ]) {
      const docker = createFakeDocker();
      docker.onRun = async (args) => {
        docker.add(args[args.indexOf("--name") + 1]!, args);
        return fail();
      };
      await scanWith(docker).catch((err: Error) => assert.equal(err.message, "spawn failed"));
      assert.equal(docker.runs().length, 1);
      assert.deepEqual(docker.names(), []);
    }
  });

  it("kills a hung client with SIGKILL and reports the timeout as exit 124", async () => {
    // Like the Docker CLI, this child survives SIGTERM.
    const res = await defaultBuildExecCommand(
      process.execPath,
      ["-e", "process.on('SIGTERM', () => {}); setInterval(() => {}, 1000)"],
      { timeoutMs: 1_000, killSignal: "SIGKILL" },
    );
    assert.equal(res.exitCode, 124);

    let killSignal: unknown;
    const docker = createFakeDocker();
    await scanWith(docker, {
      execCommand: async (bin: string, args: string[], opts?: Record<string, unknown>) => {
        if (args[0] === "run") killSignal = opts?.killSignal;
        return docker.execCommand(bin, args);
      },
    });
    assert.equal(killSignal, "SIGKILL");
  });

  it("never overlaps scans, backs off after a timeout and keeps the last known packages", async () => {
    let clock = Date.parse("2026-12-23T10:00:00Z");
    const docker = createFakeDocker({ now: () => clock });
    const shared = { scanState: createInventoryScanState(), now: () => clock };
    let active = 0;
    let maxActive = 0;
    let result = { exitCode: 0, stdout: JSON.stringify({ packages: [PACKAGE] }), stderr: "" };
    docker.onRun = async () => {
      active += 1;
      maxActive = Math.max(maxActive, active);
      await new Promise((r) => setTimeout(r, 20));
      active -= 1;
      return result;
    };

    await Promise.all([scanWith(docker, shared), scanWith(docker, shared)]);
    assert.equal(docker.runs().length, 2);
    assert.equal(maxActive, 1, "scan containers must not overlap");

    result = { exitCode: 124, stdout: "", stderr: "" };
    const timedOut = await scanWith(docker, shared);
    assert.equal(timedOut.packages.length, 1, "a timeout must not report an empty store");
    const deferred = await scanWith(docker, shared);
    assert.equal(deferred.packages.length, 1);
    assert.equal(docker.runs().length, 3, "no new container during backoff");

    clock += SCAN_BACKOFF_BASE_MS;
    await scanWith(docker, shared);
    assert.equal(docker.runs().length, 4);
    clock += SCAN_BACKOFF_BASE_MS;
    await scanWith(docker, shared);
    assert.equal(docker.runs().length, 4, "a second timeout doubles the backoff");

    clock += SCAN_BACKOFF_BASE_MS;
    result = { exitCode: 0, stdout: JSON.stringify({ packages: [] }), stderr: "" };
    const recovered = await scanWith(docker, shared);
    assert.equal(recovered.packages.length, 0);
    await scanWith(docker, shared);
    assert.equal(docker.runs().length, 6, "a completed scan resets the backoff");
  });

  it("sweeps only its own abandoned never-started helpers", async () => {
    const old = Date.now() - 3_600_000;
    const docker = createFakeDocker({ now: () => old });
    const runArgs = await captureScanRunArgs();
    const withoutLabel = runArgs.filter((a) => a !== "--label" && !a.startsWith(`${HELPER_LABEL}=`));

    docker.add("own-labelled", runArgs);
    docker.add("own-before-labels", withoutLabel);
    docker.add("running", runArgs, "running");
    docker.add("foreign-script", [...withoutLabel.slice(0, -1), "print('foreign')"]);
    docker.add("unknown-role", runArgs.map((a) => (a.startsWith(`${HELPER_LABEL}=`) ? `${HELPER_LABEL}=toString` : a)));
    docker.add("no-auto-remove", runArgs.filter((a) => a !== "--rm"));
    docker.add("other-volume", runArgs.map((a) => a.replace(STORAGE_CTX.volumes.packages, "other-volume")));
    const extraMount = docker.add("extra-mount", runArgs);
    docker.containers.get(extraMount)!.doc.Mounts.push({ Type: "bind", Source: "/home" });
    const started = docker.add("started-before", runArgs);
    docker.containers.get(started)!.doc.State.StartedAt = "2026-12-23T10:00:00Z";
    const recent = docker.add("recent", runArgs);
    docker.containers.get(recent)!.doc.Created = new Date().toISOString();

    const removed = await sweepNeverStartedHelpers({
      packagesVolume: STORAGE_CTX.volumes.packages,
      execCommand: docker.execCommand,
    });

    assert.equal(removed.length, 2);
    assert.deepEqual(docker.names(), [
      "running",
      "foreign-script",
      "unknown-role",
      "no-auto-remove",
      "other-volume",
      "extra-mount",
      "started-before",
      "recent",
    ]);
    assert.ok(docker.calls.filter((c) => c[0] === "rm").every((c) => !c.includes("--force")));
  });

  it("removes a never-started Store.collect container but never kills a running eviction", async () => {
    for (const status of ["created", "running"] as const) {
      const docker = createFakeDocker();
      docker.onRun = async (args) => {
        const name = args[args.indexOf("--name") + 1]!;
        if (name.startsWith("fullmagvalid-store-collect-")) {
          docker.add(name, args, status);
          return { exitCode: 124, stdout: "", stderr: "" };
        }
        return { exitCode: 0, stdout: JSON.stringify({ packages: [] }), stderr: "" };
      };
      const { report } = await runPostBuildCleanup({
        mainRepo: "/repo/fullmag",
        nodeId: "eos",
        storageContext: STORAGE_CTX,
        execCommand: docker.execCommand,
        diskProbe: async () => ({ freeBytes: 500 * 1024 ** 3, usedPct: 20 }),
        sleep: async () => {},
      });
      assert.equal(docker.names().length, status === "running" ? 1 : 0);
      assert.ok(docker.calls.filter((c) => c[0] === "rm").every((c) => !c.includes("--force")));
      assert.ok(report.errors.some((e: string) => e.includes("kod 124")));
    }
  });

  it("sweeps leftovers on start and again while a slot is leased, without starting new scans", async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-prov-sweep-"));
    mkdirSync(path.join(dir, "scripts"));
    writeFileSync(path.join(dir, "scripts", "docker_dev.py"), "");
    writeFileSync(path.join(dir, "scripts", "docker_shared_build_storage.py"), "");
    const docker = createFakeDocker({ now: () => Date.now() - 3_600_000 });
    const runArgs = await captureScanRunArgs();
    docker.onRun = async () => ({ exitCode: 0, stdout: JSON.stringify({ packages: [] }), stderr: "" });
    docker.add("left-by-previous-process", runArgs);
    docker.add("foreign", runArgs.filter((a) => a !== "--rm"));

    const ac = new AbortController();
    const loop = runConcurrentProvisionerLoops({
      portalUrl: "http://portal.invalid",
      token: "prov-tok",
      nodeId: "eos",
      mainRepo: dir,
      slotPool: {
        maxSlots: 1,
        reconcileOnStartup: async () => [],
        reapExpiredIdleSlots: async () => [],
        listSlots: () => [{ slot_id: "valid-slot-1", state: "leased" }],
      },
      networkRegistry: { reconcileOnStartup: async () => {} },
      buildInventoryIntervalMs: 5_000,
      fetchImpl: async () => new Response(null, { status: 204 }),
      signal: ac.signal,
      execCommand: async (bin: string, args: string[]) =>
        bin === "python3"
          ? {
              exitCode: 0,
              stdout: JSON.stringify({ project_id: STORAGE_CTX.projectId, volumes: STORAGE_CTX.volumes }),
              stderr: "",
            }
          : docker.execCommand(bin, args),
    });
    const until = async (done: () => boolean) => {
      const deadline = Date.now() + 15_000;
      while (!done() && Date.now() < deadline) await new Promise((r) => setTimeout(r, 25));
    };
    try {
      await until(() => docker.runs().length === 1 && docker.containers.size === 1);
      assert.deepEqual(docker.names(), ["foreign"]);
      docker.add("created-after-timeout", runArgs);
      await until(() => docker.containers.size === 1);
      assert.deepEqual(docker.names(), ["foreign"]);
      assert.equal(docker.runs().length, 1, "no inventory scan while a slot is leased");
    } finally {
      ac.abort();
      await loop.catch(() => {});
      rmSync(dir, { recursive: true, force: true });
    }
  });
});

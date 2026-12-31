import assert from "node:assert/strict";
import { test } from "node:test";
import { bindInventoryEngine, scanBuiltPackages } from "../../../adapters/fullmag-provisioner/build-inventory.mjs";
import { SlotPoolManager, managedDiskProbe } from "../../../adapters/fullmag-provisioner/slot-pool.mjs";

const GiB = 1024 ** 3;
const store = "a".repeat(64);
const graph = { quality: "observed", scope: "podman-graph-filesystem", store_sha256: store,
  capacity_bytes: 100 * GiB, available_bytes: 40 * GiB, available_inodes: 2000,
  additive: false, authorizes_writes: false };
const report = { schema: "fullmag.engine-capacity.v1", engine: "podman", store_sha256: store,
  minimum_bytes: 32 * GiB, minimum_inodes: 256, graph, authorizes_writes: false };
const reply = (value: unknown) => ({ exitCode: 0, stdout: JSON.stringify(value), stderr: "" });

test("slot probe separates checkout and Podman pressure and never trusts a partial graph observation", async () => {
  const checkout = async () => ({ freeBytes: 150 * GiB, usedPct: 20 });
  const result = await managedDiskProbe("/repo", "/worktrees", async (bin: string, args: string[], opts: { cwd: string }) => {
    assert.equal(bin, "python3");
    assert.deepEqual(args, ["-B", "scripts/docker_storage_inventory.py", "--engine-capacity"]);
    assert.equal(opts.cwd, "/repo");
    return reply(report);
  }, checkout);
  assert.equal(result.freeBytes, 40 * GiB);
  assert.equal(result.usedPct, 60);
  const local = await managedDiskProbe("/repo", "/root", async () => reply(report),
    async () => ({ freeBytes: 4 * GiB, usedPct: 93 }));
  assert.equal(local.freeBytes, 4 * GiB);
  assert.equal(local.usedPct, 93);
  for (const change of [{ graph: null }, { graph: { ...graph, quality: "unknown" } },
    { graph: { ...graph, store_sha256: "f".repeat(64) } }, { graph: { ...graph, available_inodes: -1 } },
    { graph: { ...graph, available_bytes: 200 * GiB } }, { minimum_bytes: 1 }, { engine: "other" }]) {
    await assert.rejects(() => managedDiskProbe("/repo", "/", async () => reply({ ...report, ...change }), checkout),
      /DISK_PROBE_UNKNOWN/);
  }
  await assert.rejects(() => managedDiskProbe("/repo", "/", async () => ({ ...reply(report), exitCode: 2 }), checkout),
    /DISK_PROBE_UNKNOWN/);
  const docker = await managedDiskProbe("/repo", "/", async () => reply({ ...report, engine: "docker",
    graph: "deferred-to-launcher" }), checkout);
  assert.equal(docker.freeBytes, 150 * GiB);
});

test("production preflight blocks force and cold creation before Git when only the graph is full", async () => {
  for (const change of [{ available_bytes: 30 * GiB }, { available_inodes: 10 }]) {
    const calls: string[][] = [];
    const pool = new SlotPoolManager({ mainRepo: process.cwd(), nodeId: "probe",
      execCommand: async (_bin: string, args: string[]) => {
        calls.push(args);
        return reply({ ...report, graph: { ...graph, ...change } });
      } });
    for (const forceRebuild of [false, true]) {
      await assert.rejects(() => pool.acquireSlot({ attemptId: "cold", commitSha: "a".repeat(40),
        needsUi: false, forceRebuild }), /DISK_PRESSURE_ABORT/);
    }
    assert.equal(calls.length, 2);
    assert.ok(calls.every((args) => args.includes("--engine-capacity")));
    assert.ok(pool.listSlots().every((slot: { state: string }) => slot.state === "empty"));
  }
});

test("low space cannot cause a failed frontend promotion to retire a healthy warm backend", async () => {
  const commitSha = "a".repeat(40);
  let freeBytes = 80 * GiB;
  const calls: string[][] = [];
  const pool = new SlotPoolManager({ mainRepo: process.cwd(), nodeId: "eos",
    diskProbe: async () => ({ freeBytes, usedPct: 50 }),
    checkReadiness: async () => ({ cleanGit: true, backendCommitSha: commitSha, frontendHttpOk: false }),
    execCommand: async (_bin: string, args: string[]) => {
      calls.push(args);
      if (args.includes("register")) return reply({ repo_root: args[args.indexOf("--repo-root") + 1],
        worktree_id: "valid-slot-1-1234567890abcdef", task_id: "valid-slot-1", owner: "fullmagvalid", state: "active" });
      return reply({});
    } });
  const first = await pool.acquireSlot({ attemptId: "first", commitSha, needsUi: false });
  await pool.releaseSlot({ slotId: first.slotId, attemptId: "first" });
  freeBytes = 1;
  calls.length = 0;
  await assert.rejects(() => pool.acquireSlot({ attemptId: "frontend", commitSha, needsUi: true }),
    /DISK_PRESSURE_ABORT/);
  assert.equal(pool.listSlots()[0].state, "warm_idle");
  assert.deepEqual(calls, []);
  const next = await pool.acquireSlot({ attemptId: "reuse", commitSha, needsUi: false });
  assert.equal(next.reusedWarmSlot, true);
});

test("inventory leaves pressure unknown after the engine probe fails", async () => {
  const snapshot = await scanBuiltPackages({
    mainRepo: process.cwd(), nodeId: "eos",
    storageContext: { volumes: { packages: "fullmag-shared-packages-v1-test" } },
    execCommand: async (bin: string) => bin === "python3" ? { ...reply(report), exitCode: 2 } : reply({}),
  });
  assert.equal(snapshot.free_disk_bytes, null);
  assert.equal(snapshot.disk_used_pct, null);
});

test("inventory commands remain on the launcher socket and reject drift before service or helper actions", async () => {
  const commands: string[][] = [];
  const pin = { ...report, endpoint: "unix:///run/user/1010/podman.sock", session_sha256: "e".repeat(64) };
  let snapshot = pin;
  const bound = await bindInventoryEngine("/repo", async (bin: string, args: string[]) => {
    if (bin === "python3") {
      assert.deepEqual(args, ["-B", "scripts/docker_storage_inventory.py", "--engine-capacity"]);
      return reply(snapshot);
    }
    commands.push([bin, ...args]);
    return reply({});
  });
  await bound.execCommand("docker", ["volume", "ls"]);
  await bound.execCommand("git", ["show"]);
  await bound.execCommand("docker", ["run", "--rm", "image"]);
  assert.deepEqual(commands, [
    ["docker", "--host", pin.endpoint, "volume", "ls"],
    ["git", "show"],
    ["docker", "--host", pin.endpoint, "run", "--pull", "never", "--rm", "image"],
  ]);
  for (const change of [{ endpoint: "unix:///new.sock" }, { session_sha256: "b".repeat(64) },
    { store_sha256: "c".repeat(64) }, { engine: "docker" }]) {
    snapshot = { ...pin, ...change };
    for (const action of ["rm", "exec", "run"]) {
      await assert.rejects(() => bound.execCommand("docker", [action, "id"]), /INVENTORY_ENGINE_CHANGED/);
    }
    await assert.rejects(() => bound.recheck(), /INVENTORY_ENGINE_CHANGED/);
  }
  assert.equal(commands.length, 3);
  for (const endpoint of ["tcp://example", "unix:///old/../other", "", "unix:///socket\\n", "unix:///socket\n"]) {
    await assert.rejects(() => bindInventoryEngine("/repo", async () => reply({ ...pin, endpoint })),
      /INVENTORY_ENGINE_UNKNOWN/);
  }
});

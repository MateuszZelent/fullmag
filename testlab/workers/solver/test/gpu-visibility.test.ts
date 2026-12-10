import assert from "node:assert/strict";
import childProcess from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { syncBuiltinESMExports } from "node:module";
import { test } from "node:test";
import { detectVisibleNvidiaGpus, parseNvidiaSmiGpuList } from "../../common/src/telemetry.ts";
import * as provisioner from "../../../adapters/fullmag-provisioner/server.mjs";

const cards = ["GPU-abca1111-0000", "GPU-abca2222-0000", "GPU-cdef3333-0000"];
const devices = cards.map((uuid, index) => ({ index, uuid, model: "Same model", vram_total_mb: 8192 }));
const csv = devices.map((d) => `${d.index}, ${d.uuid}, ${d.model}, ${d.vram_total_mb}`).join("\n");
const uuids = (rows: { uuid: string }[]) => rows.map((d) => d.uuid);

for (const [name, parse] of [["worker", parseNvidiaSmiGpuList], ["provisioner", provisioner.parseNvidiaSmiGpuList]] as const) {
  test(`${name} preserves CUDA order and stops at the first invalid index or ambiguous prefix`, () => {
    assert.deepEqual(uuids(parse(csv)), cards);
    assert.deepEqual(uuids(parse(csv, "2,0,-1,1")), [cards[2], cards[0]]);
    assert.deepEqual(uuids(parse(csv, "GPU-c,GPU-abca,1")), [cards[2]]);
    assert.deepEqual(uuids(parse(csv, "2,9,1")), [cards[2]]);
    assert.deepEqual(uuids(parse(csv, "-1,1")), []);
    assert.deepEqual(uuids(parse(csv, "all")), []);
    assert.deepEqual(uuids(parse(csv, "GPU-c,0")), [cards[2]]);
    assert.deepEqual(uuids(parse(csv, "2,GPU-abca1111")), [cards[2]]);
    assert.deepEqual(uuids(parse(csv, "2,+0")), [cards[2], cards[0]]);
    assert.deepEqual(uuids(parse(csv, "2,0foo,1")), [cards[2], cards[0], cards[1]]);
    assert.deepEqual(uuids(parse(csv, "0,0x2")), []);
    assert.deepEqual(uuids(parse(csv, " GPU-c,GPU-abca1111")), []);
    assert.deepEqual(uuids(parse(csv, "GPU-C, GPU-abca1111")), [cards[2]]);
  });
}

test("worker applies both masks to explicit inventory, including an empty outer grant", async () => {
  const env = { FULLMAGVALID_VISIBLE_GPUS_JSON: JSON.stringify(devices) };
  assert.deepEqual(uuids(await detectVisibleNvidiaGpus({ ...env, NVIDIA_VISIBLE_DEVICES: "none", CUDA_VISIBLE_DEVICES: "0" })), []);
  assert.deepEqual(uuids(await detectVisibleNvidiaGpus({ ...env, NVIDIA_VISIBLE_DEVICES: `${cards[0]},${cards[2]}`, CUDA_VISIBLE_DEVICES: `${cards[2]},${cards[0]}` })), [cards[2], cards[0]]);
  assert.deepEqual(uuids(await detectVisibleNvidiaGpus({ ...env, NVIDIA_VISIBLE_DEVICES: cards[2], CUDA_VISIBLE_DEVICES: cards[1] })), []);
  assert.deepEqual(uuids(await detectVisibleNvidiaGpus({ ...env, CUDA_VISIBLE_DEVICES: "" })), []);
});

test("worker resolves CUDA ordinals within the outer grant and preserves the explicit UUID", async () => {
  const env = { FULLMAGVALID_VISIBLE_GPUS_JSON: JSON.stringify(devices.toReversed()) };
  assert.deepEqual(uuids(await detectVisibleNvidiaGpus({ ...env, NVIDIA_VISIBLE_DEVICES: "2,0,", CUDA_VISIBLE_DEVICES: "1,0" })), [cards[2], cards[0]]);
  assert.deepEqual(uuids(await detectVisibleNvidiaGpus({ ...env, NVIDIA_VISIBLE_DEVICES: cards[2], CUDA_VISIBLE_DEVICES: "2" })), []);
  assert.deepEqual(uuids(await detectVisibleNvidiaGpus({ ...env, NVIDIA_DRIVER_CAPABILITIES: "utility" })), []);
});

test("worker live NVML inventory obeys both masks", async (t) => {
  const dir = mkdtempSync(path.join(tmpdir(), "testlab-visible-gpus-"));
  const oldPath = process.env.PATH;
  t.after(() => {
    if (oldPath === undefined) delete process.env.PATH;
    else process.env.PATH = oldPath;
    rmSync(dir, { recursive: true, force: true });
  });
  writeFileSync(path.join(dir, "nvidia-smi"), `#!/bin/sh\nprintf '%s\\n' '${csv}'\n`, { mode: 0o700 });
  process.env.PATH = dir;
  assert.deepEqual(uuids(await detectVisibleNvidiaGpus({ NVIDIA_VISIBLE_DEVICES: cards[2], CUDA_VISIBLE_DEVICES: "0" })), [cards[2]]);
  assert.deepEqual(uuids(await detectVisibleNvidiaGpus({ NVIDIA_VISIBLE_DEVICES: "void", CUDA_VISIBLE_DEVICES: "0" })), []);
});

const nvidia = (Count: number, DeviceIDs: string[] = []) => ({ Driver: "nvidia", Count, DeviceIDs });
const liveCard2 = `0, ${cards[2]}, Same model, 8192`;
const cases = [
  { name: "container CUDA and NVIDIA masks", env: [`NVIDIA_VISIBLE_DEVICES=${cards[2]}`, `CUDA_VISIBLE_DEVICES=${cards[0]}`],
    requests: [nvidia(-1)], live: csv, expected: [] },
  { name: "count-only host fallback", env: ["NVIDIA_VISIBLE_DEVICES=all"], requests: [nvidia(1)], live: null, expected: [] },
  { name: "Docker UUID and outer NVIDIA grant", env: [`NVIDIA_VISIBLE_DEVICES=${cards[1]}`],
    requests: [nvidia(0, [cards[2]])], live: null, expected: [] },
  { name: "Docker UUID and CUDA order", env: ["NVIDIA_VISIBLE_DEVICES=all", `CUDA_VISIBLE_DEVICES=${cards[2]},${cards[0]}`],
    requests: [nvidia(0, [cards[2]])], live: null, expected: [cards[2]] },
  { name: "positive count with inside UUID", env: [], requests: [nvidia(1)], live: liveCard2, expected: [cards[2]] },
  { name: "positive count with inconsistent live inventory", env: [], requests: [nvidia(1)], live: csv, expected: [] },
  { name: "different host and container ordinals", env: ["NVIDIA_VISIBLE_DEVICES=2", "CUDA_VISIBLE_DEVICES=0"],
    requests: [nvidia(0, ["2"])], live: liveCard2, expected: [cards[2]] },
  { name: "different Docker and NVIDIA host ordinals", env: ["NVIDIA_VISIBLE_DEVICES=0", "CUDA_VISIBLE_DEVICES=0"],
    requests: [nvidia(0, ["2"])], live: liveCard2, expected: [] },
  { name: "unavailable probe without Docker grant", env: ["NVIDIA_VISIBLE_DEVICES=all"], requests: [], live: null, expected: [] },
  { name: "empty live inventory", env: [], requests: [nvidia(-1)], live: "", expected: [] },
  { name: "unlimited Docker grant", env: ["NVIDIA_VISIBLE_DEVICES=all"], requests: [nvidia(-1)], live: null, expected: cards },
];
for (const { name, env, requests, live, expected } of cases) {
  test(`provisioner respects ${name}`, (t) => {
    const mock = t.mock.method(childProcess, "execFileSync", (command: string, args: string[]) => {
      if (command === "nvidia-smi") return csv;
      assert.equal(command, "docker");
      if (args[0] === "ps") return "testlab-runner-solver-1\tUp (healthy)\t\tgroup\tgroup_default\n";
      if (args[0] === "inspect") {
        return JSON.stringify([{ Id: "a".repeat(64), State: { Running: true }, Config: { Env: env }, HostConfig: { DeviceRequests: requests } }]);
      }
      assert.equal(args[0], "exec");
      assert.equal(args[1], "a".repeat(64));
      if (live === null) throw new Error("nvidia-smi unavailable in this container");
      return live;
    });
    syncBuiltinESMExports();
    try { assert.deepEqual(uuids(provisioner.detectHostGpus().gpu_devices), expected); }
    finally { mock.mock.restore(); syncBuiltinESMExports(); }
  });
}

for (const stage of ["ps", "inspect", "replaced"] as const) {
  test(`provisioner withholds host inventory when the solver cannot be verified (${stage})`, (t) => {
    let inspected = 0;
    let hostProbes = 0;
    const mock = t.mock.method(childProcess, "execFileSync", (command: string, args: string[]) => {
      if (command === "nvidia-smi") { hostProbes++; return csv; }
      if (args[0] === stage) throw new Error("Docker temporarily unavailable");
      if (args[0] === "ps") return "testlab-runner-solver-1\tUp (healthy)\t\tgroup\tgroup_default\n";
      if (args[0] === "inspect") {
        return JSON.stringify([{ Id: (++inspected === 1 ? "a" : "b").repeat(64), State: { Running: true },
          Config: { Env: [] }, HostConfig: { DeviceRequests: [nvidia(-1)] } }]);
      }
      throw new Error("container exited during probe");
    });
    syncBuiltinESMExports();
    try {
      assert.deepEqual(provisioner.detectHostGpus().gpu_devices, []);
      assert.equal(hostProbes, stage === "replaced" ? 1 : 0);
      assert.equal(inspected, stage === "replaced" ? 2 : 0);
    } finally { mock.mock.restore(); syncBuiltinESMExports(); }
  });
}

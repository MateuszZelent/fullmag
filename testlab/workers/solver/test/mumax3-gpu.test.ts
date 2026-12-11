import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { test, type TestContext } from "node:test";
import { Mumax3OracleAdapter } from "../dist/index.js";

const allocated = "GPU-1234";
const other = "GPU-5678";
const cid = "a".repeat(64);

async function execute(t: TestContext, options: {
  interruption?: "failed" | "cancelled" | "timed_out";
  cleanup?: "removed" | "absent" | "alive" | "unavailable";
  devices?: readonly string[];
  legacy?: boolean;
  native?: boolean;
  missingCid?: boolean;
  spoofedBanner?: boolean;
  leaveChild?: boolean;
  noLauncher?: boolean;
}) {
  const dir = mkdtempSync(path.join(tmpdir(), "testlab-oracle-gpu-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  writeFileSync(path.join(dir, "reference.mx3"), "// tiny script\n");
  const bin = path.join(dir, "fake-runtime");
  const pidFile = JSON.stringify(path.join(dir, "solver.pid"));
  const devices = options.devices ?? [];
  const childPid = path.join(dir, "remaining-pid");
  writeFileSync(bin, `#!/bin/sh
set -eu
case "$1" in
  -I)
    shift 3
    echo '${JSON.stringify(devices.map(uuid => ({ uuid, name: "NVIDIA RTX" })))}' >&3
    exec 3>&-
    exec "$@" ;;
  -v) echo 'MuMax3 mock'; exit 0 ;;
  run)
    while [ "$#" -gt 1 ]; do
      if [ "$1" = "--cidfile" ]; then ${options.missingCid ? ":" : `echo "${cid}" > "$2"`}; fi
      shift
    done ;;
  top) echo PID; echo 98765; exit 0 ;;
  rm) ${options.cleanup === "removed" ? 'echo "$3"; exit 0' : options.missingCid ? "exit 0" : "exit 1"} ;;
  ps) ${options.cleanup === "absent" ? "exit 0" : options.cleanup === "alive" ? `echo '${cid}'; exit 0` : "exit 1"} ;;
  --query-compute-apps=pid,gpu_uuid)
    echo '999999, GPU-0000'
    ${devices.map(uuid => `echo "$(cat ${pidFile}), ${uuid}"`).join("\n    ")}
    exit 0 ;;
esac
echo ${options.native ? "$$" : "98765"} > ${pidFile}
${options.leaveChild ? `(trap '' TERM; exec sleep 6) </dev/null >/dev/null 2>&1 & echo "$!" > ${JSON.stringify(childPid)}` : ""}
echo '//GPU info: ${options.spoofedBanner ? "different card" : "NVIDIA RTX"}(24564MB)'
${options.interruption === "cancelled" || options.interruption === "timed_out" ? "exec sleep 5" : ""}
exit ${options.interruption === "failed" ? "1" : "0"}
`, { mode: 0o700 });
  const control = new AbortController();
  const adapter = new Mumax3OracleAdapter({
    dockerImage: options.native ? null : "oracle:test",
    dockerBin: options.noLauncher ? bin + "-missing" : bin,
    mumax3Bin: options.native ? bin : null, nvidiaSmiBin: bin, pythonBin: options.noLauncher ? bin + "-missing" : bin,
    gpuProbe: async () => ({ sample: {
      deviceId: allocated, model: "NVIDIA RTX", driverVersion: "560",
      gpuUtilPct: 90, vramUsedBytes: 512, exclusive: true,
    } }),
  });
  const noop = async () => {};
  const result = await adapter.executeAttempt({
    packageDir: dir, workDir: dir, outputDir: path.join(dir, "output"),
    assignment: {
      attempt_id: "mx", requested_profile: "mumax3-cuda-fp32", timeout_s: 30,
      allocated_gpu: { uuid: options.legacy ? "node:host:gpu-0" : allocated, model: "NVIDIA RTX", node_id: "host" },
    },
    signal: control.signal,
    isCancelled: () => options.interruption === "cancelled" && control.signal.aborted,
    isTimedOut: () => options.interruption === "timed_out" && control.signal.aborted,
    appendLog: (_stage: string, line: string) => {
      if (line.startsWith("//GPU info:") && ["cancelled", "timed_out"].includes(options.interruption ?? "")) {
        control.abort();
      }
    },
    updateStage: noop, flushLogs: noop, setTargetExecutionId: noop,
    uploadArtifact: noop, uploadFile: noop,
  } as Parameters<Mumax3OracleAdapter["executeAttempt"]>[0]);
  const receipt = JSON.parse(readFileSync(path.join(dir, "output", "oracle_execution.json"), "utf8"));
  return { result, receipt, childPid };
}

for (const interruption of ["failed", "cancelled", "timed_out"] as const) {
  for (const cleanup of ["removed", "absent", "alive", "unavailable"] as const) {
    test(`MuMax3 Docker ${interruption} confirms stop only with cleanup evidence (${cleanup})`, async (t) => {
      const { result, receipt } = await execute(t, { interruption, cleanup });
      const stopped = cleanup === "removed" || cleanup === "absent";
      assert.equal(result.targetConfirmedStopped, stopped);
      assert.equal(receipt.target_confirmed_stopped, stopped);
      assert.equal(result.status, interruption === "cancelled" ? "cancelled" : "failed");
      if (interruption !== "failed") assert.equal(result.verdict, interruption);
      if (interruption === "failed" && !stopped) assert.equal(result.verdict, "infra_error");
    });
  }
}

for (const native of [true, false]) {
  for (const devices of [[], [allocated], [other], [allocated, other]]) {
    test(`MuMax3 ${native ? "native" : "Docker"} checks the GPU identity (${devices.join(",") || "unknown"})`, async (t) => {
      const { result, receipt } = await execute(t, { native, devices });
      const confirmed = devices.length === 1 ? devices[0] : null;
      assert.equal(result.confirmedGpuUuid, confirmed);
      assert.equal(receipt.confirmed_gpu_uuid, confirmed);
      assert.equal(receipt.gpu_evidence_source, native ? "cuda_single_device_and_banner" : "container_compute_pid");
      assert.equal(result.resolvedSolverSpec?.gpu_uuid, confirmed);
      const proof = result.fidelityChecks?.find(check => check.check_id === "mumax3_compute_gpu");
      assert.equal(proof?.expected, allocated);
      assert.deepEqual(proof?.observed, confirmed ?? devices);
      assert.equal(proof?.passed, confirmed === allocated);
      if (!confirmed) assert.equal(result.verdict, "incomplete");
      else if (confirmed !== allocated) assert.equal(result.verdict, "infra_error");
      else assert.equal(result.status, "completed");
    });
  }
}

test("unassigned legacy MuMax3 preserves compatibility without inventing a UUID", async (t) => {
  const { result, receipt } = await execute(t, { legacy: true });
  assert.equal(result.status, "completed");
  assert.equal(result.confirmedGpuUuid, null);
  assert.equal(receipt.allocated_gpu_uuid, null);
  assert.equal(result.verdict, undefined);
});

test("an interrupted Docker client cannot prove absence before receiving the CID", async t => {
  const { result } = await execute(t, { interruption: "timed_out", missingCid: true });
  assert.equal(result.targetConfirmedStopped, false);
});

test("a missing Docker or Python executable has not started an external job", async t => {
  for (const native of [true, false]) {
    const { result } = await execute(t, { native, noLauncher: true });
    assert.equal(result.verdict, "infra_error");
    assert.equal(result.status, "failed");
    assert.equal(result.targetConfirmedStopped, true);
  }
});

test("native process numbers alone cannot confirm a GPU whose driver name contradicts the banner", async t => {
  const { result } = await execute(t, { native: true, devices: [allocated], spoofedBanner: true });
  assert.equal(result.confirmedGpuUuid, null);
  assert.equal(result.verdict, "incomplete");
});

test("a failed native command cannot release its card with a surviving process in the job group", async t => {
  const { result, childPid } = await execute(t, { native: true, devices: [allocated], leaveChild: true, interruption: "failed" });
  const pid = Number(readFileSync(childPid, "utf8").trim());
  const live = () => {
    try { return !/^State:\s+[ZX]/m.test(readFileSync("/proc/" + pid + "/status", "utf8")); }
    catch { return false; }
  };
  if (result.targetConfirmedStopped) assert.equal(live(), false);
  assert.equal(live(), false, "the adapter drains even a child that ignores SIGTERM");
});

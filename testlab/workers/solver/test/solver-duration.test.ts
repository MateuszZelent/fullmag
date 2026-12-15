import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { test, type TestContext } from "node:test";

import { ProcessTelemetryCollector, WorkerRunnerLoop } from "@testlab/worker-common";
import { ProcessSolverTargetAdapter } from "../dist/index.js";

async function execute(t: TestContext, device: "cpu" | "gpu", duration: number | null, fail = false) {
  const dir = mkdtempSync(path.join(tmpdir(), "solver-duration-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const output = path.join(dir, "output");
  const pkg = path.join(dir, "package");
  mkdirSync(pkg);
  mkdirSync(output);
  writeFileSync(path.join(pkg, "scenario.py"), "# executed by the managed backend\n");

  let clock = 1_000n;
  t.mock.method(process.hrtime, "bigint", () => clock);
  t.mock.timers.enable({ apis: ["setInterval"] });
  let released = 0;
  let afterRelease = 0;
  let samples: { metric: string; value: number; t_ms: number }[] = [];
  const adapter = new ProcessSolverTargetAdapter({
    gpuProbe: async () => {
      if (released) afterRelease++;
      return { sample: {
        deviceId: "GPU-1234", driverVersion: "test", gpuUtilPct: released ? 0 : 80,
        vramUsedBytes: 1234, exclusive: true,
      } };
    },
  });
  adapter.checkReady = async () => ({ ready: true, detail: "ready" });
  const noop = async () => {};
  const request = adapter.executeAttempt({
    packageDir: pkg, workDir: dir, outputDir: output, signal: new AbortController().signal,
    assignment: {
      attempt_id: "cube", scenario_id: "cube", version_id: "cube@v10",
      requested_profile: "fullmag-fdm-" + device, target_checkout: "slot",
      requested_lane: "fdm_" + device, environment: { capabilities: [] },
      evidence_tier: "runtime_solver", manifest: { assertions: [] },
      allocated_gpu: device === "gpu" ? { uuid: "GPU-1234", node_id: "host" } : null,
    },
    isCancelled: () => false, isTimedOut: () => false, appendLog: () => {},
    updateStage: noop, flushLogs: noop, emitEvent: noop, setTargetExecutionId: noop, uploadFile: noop,
    uploadArtifact: async (name: string, value: string) => {
      if (name === "telemetry.jsonl") samples = value.trim().split("\n").map(line => JSON.parse(line));
    },
    provisionFullmagCheckout: async () => ({
      checkoutId: "slot", commitSha: "b".repeat(40), ephemeralDir: "/tmp/example", backendContainer: "backend",
    }),
    executeFullmagBackendPython: async () => {
      clock += 68_000_000_000n;
      if (fail) throw new Error("backend failed");
      return { exitCode: 0, targetConfirmedStopped: true, outputFiles: [], durationMs: duration,
        rusage: { cpuTimeS: 1.5, ramPeakBytes: 8192 } };
    },
    cleanupFullmagEphemeralDir: async () => {
      released++;
      clock += 20_000_000_000n;
      t.mock.timers.tick(500);
    },
  } as Parameters<ProcessSolverTargetAdapter["executeAttempt"]>[0]);

  if (fail) {
    await assert.rejects(request, /backend failed/);
    t.mock.timers.tick(500);
  }
  const result = fail ? null : await request;
  assert.equal(released, 1);
  assert.equal(afterRelease, 0, "the previous attempt cannot sample an idle or reassigned GPU");
  return { result, samples };
}

for (const device of ["cpu", "gpu"] as const) {
  test("managed " + device + " reports the backend duration without transport or cleanup", async (t) => {
    const { result, samples } = await execute(t, device, 60_493);
    assert.equal(result?.solverDurationMs, 60_493);
    assert.equal(result?.solverExitCode, 0);
    assert.equal(samples.find(row => row.metric === "solver_duration_ms")?.value, 60_493);
    assert.ok(samples.every(row => row.t_ms <= 68_000));
    if (device === "gpu") assert.equal(result?.telemetry?.gpu_avg_util_pct, 80);
  });
}

test("missing backend timing uses the measured interval before cleanup", async (t) => {
  const { result } = await execute(t, "cpu", null);
  assert.equal(result?.solverDurationMs, 68_000);
});

test("a failed backend request stops telemetry and releases its workspace", async (t) => {
  await execute(t, "gpu", null, true);
});

test("the provisioner protocol preserves valid measurements and never invents a one-millisecond result", async () => {
  const values = [60_493, undefined, null, 0, -1, 0.1, "100"];
  const durations: (number | null)[] = [];
  const runner = new WorkerRunnerLoop({
    client: {
      claimNext: async () => ({ attempt_id: "timing", mode: "solver_headless", timeout_s: 1200,
        environment: { capabilities: [] } }),
      heartbeat: async () => ({}), fetchPackage: async () => ({ files: {} }),
      postEvents: async () => {}, completeAttempt: async () => {},
      requestProvision: async () => ({ job_id: "one", status: "pending" }),
      getProvisionJob: async () => ({ job_id: "one", status: "ready",
        result: { exit_code: 0, duration_ms: values[durations.length] } }),
    },
    workerId: "test", workerType: "runner-solver", capabilities: [],
    supportedModes: ["solver_headless"], logger: () => {},
    executor: async (ctx) => {
      for (const _ of values) {
        const execution = await ctx.executeFullmagBackendPython!({
          checkoutId: "slot", scriptRelPath: "scenario.py", files: [], env: {}, timeoutS: 1200,
        });
        durations.push(execution.durationMs);
      }
      return { status: "completed", solverCompleted: true, solverExitCode: 0 };
    },
  });
  assert.equal(await runner.runOnce(), true);
  assert.deepEqual(durations, [60_493, null, null, null, null, null, null]);
});

test("finalization waits for the last GPU sample without probing a released device", async () => {
  let calls = 0;
  let finish!: () => void;
  const pending = new Promise<void>((resolve) => { finish = resolve; });
  const collector = new ProcessTelemetryCollector({
    attemptId: "cube", targetExecutionId: "temporary", requestedProfile: "solver-gpu",
    resolvedProfile: "solver-gpu", targetGpuUuid: "GPU-1234",
    gpuProbe: async () => {
      calls++;
      await pending;
      return { sample: {
        deviceId: "GPU-1234", driverVersion: "test", gpuUtilPct: 90, vramUsedBytes: 1234, exclusive: true,
      } };
    },
  });
  collector.start(process.pid);
  collector.stopSampling();
  const completed = collector.stop(90, null, undefined, "native-id");
  await new Promise<void>((resolve) => setImmediate(resolve));
  finish();
  const telemetry = await completed;
  assert.equal(calls, 1);
  assert.equal(telemetry.summary.gpu_avg_util_pct, 90);
  assert.ok(telemetry.rows.every(row => row.target_execution_id === "native-id"));
});

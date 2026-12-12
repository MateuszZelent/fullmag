import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { test, type TestContext } from "node:test";
import { ProcessSolverTargetAdapter } from "../dist/index.js";

async function execute(t: TestContext, outcome: "cancelled" | "timed_out" | "failed" | "completed" | "missing",
                       inaccessible = false) {
  const dir = mkdtempSync(path.join(tmpdir(), "testlab-process-stop-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const outputDir = mkdtempSync(path.join(dir, "attempt-"));
  const script = [
    "import os, time, subprocess",
    "print('group', os.getpid(), flush=True)",
    ...(outcome === "failed" ? [
      "child = subprocess.Popen(['sleep', '5'], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)",
      "print('child', child.pid, flush=True)",
      "raise SystemExit(1)",
    ] : outcome === "completed" ? [] : ["time.sleep(5)"]),
  ];
  writeFileSync(path.join(dir, "scenario.py"), script.join("\n") + "\n");
  let group = 0, child = 0;
  const control = new AbortController();
  const noop = async () => {};
  const adapter = new ProcessSolverTargetAdapter({
    pythonBin: outcome === "missing" ? path.join(dir, "missing-python") : "python3",
    gpuProbe: async () => ({ sample: null, unavailableReason: "TEST_NO_GPU_DEVICE" }),
  });
  if (outcome === "missing") {
    // The launcher disappears after the readiness probe, before spawn.
    adapter.checkReady = async () => ({ ready: true, detail: "python3" });
  }
  if (inaccessible) {
    const kill = process.kill.bind(process);
    t.mock.method(process, "kill", (pid: number, signal: NodeJS.Signals | number) => {
      if (group && pid === -group && signal === 0) {
        throw Object.assign(new Error("Group state unavailable"), { code: "EPERM" });
      }
      return kill(pid, signal);
    });
  }
  const result = await adapter.executeAttempt({
    packageDir: dir, workDir: outputDir, outputDir, signal: control.signal,
    assignment: {
      attempt_id: "attempt", scenario_id: "scenario", version_id: "v1", requested_profile: "solver-gpu",
      environment: { capabilities: [] }, evidence_tier: "runtime_solver", manifest: { assertions: [] },
      allocated_gpu: { uuid: "GPU-1234", model: "NVIDIA RTX", node_id: "host" },
    },
    isCancelled: () => outcome === "cancelled" && control.signal.aborted,
    isTimedOut: () => outcome === "timed_out" && control.signal.aborted,
    appendLog: (_stage: string, line: string) => {
      if (line.startsWith("group ")) {
        group = Number(line.slice(6));
        if (outcome === "cancelled" || outcome === "timed_out") control.abort();
      }
      if (line.startsWith("child ")) child = Number(line.slice(6));
    },
    updateStage: noop, flushLogs: noop, emitEvent: noop,
    setTargetExecutionId: noop, uploadFile: noop, uploadArtifact: noop,
  } as Parameters<ProcessSolverTargetAdapter["executeAttempt"]>[0]);
  assert.equal(group > 0, outcome !== "missing");
  return { result, child };
}

for (const outcome of ["cancelled", "timed_out"] as const) {
  for (const inaccessible of [false, true]) {
    test("Fullmag " + outcome + " confirms stop only for an empty process group (inaccessible=" +
      inaccessible + ")", async t => {
      const { result } = await execute(t, outcome, inaccessible);
      assert.equal(result.verdict, outcome);
      assert.equal(result.targetConfirmedStopped, !inaccessible);
    });
  }
}

test("a missing Python launcher cannot leave a running solver", async t => {
  const { result } = await execute(t, "missing");
  assert.equal(result.verdict, "infra_error");
  assert.equal(result.targetConfirmedStopped, true);
});

test("even exit zero cannot confirm an inaccessible Fullmag process group", async t => {
  const { result } = await execute(t, "completed", true);
  assert.equal(result.solverExitCode, 0);
  assert.equal(result.verdict, "infra_error");
  assert.equal(result.solverCompleted, false);
  assert.equal(result.targetConfirmedStopped, false);
});

test("a failed Fullmag supervisor drains its descendants even with closed output pipes", async t => {
  const { result, child } = await execute(t, "failed");
  assert.equal(result.status, "failed");
  assert.ok(child > 0);
  let status: string;
  try { status = readFileSync("/proc/" + child + "/status", "utf8"); }
  catch (error) {
    assert.equal((error as NodeJS.ErrnoException).code, "ENOENT");
    return;
  }
  assert.match(status, /^State:\s+[ZX]/m);
});

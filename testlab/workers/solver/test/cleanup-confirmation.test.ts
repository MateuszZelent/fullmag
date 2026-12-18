import assert from "node:assert/strict";
import { test, type TestContext } from "node:test";
import { WorkerProtocolClient, WorkerRunnerLoop } from "@testlab/worker-common";

type Fault = "status" | "disconnect" | "all" | "submit" | "rejected" | "wrong job" | "failed";

async function confirm(t: TestContext, fault: Fault) {
  t.mock.timers.enable({ apis: ["Date", "setTimeout"] });
  // Node's native AbortSignal.timeout uses an internal timer outside the test clock.
  t.mock.method(AbortSignal, "timeout", (ms: number) => {
    const controller = new AbortController();
    setTimeout(() => controller.abort(new DOMException("timeout", "TimeoutError")), ms);
    return controller.signal;
  });

  const writes: string[] = [];
  const reads: string[] = [];
  const lost = async (signal?: AbortSignal | null) => {
    if (!signal) throw new Error("Unbounded HTTP request");
    return new Promise<never>((_, reject) => {
      signal.addEventListener("abort", () => reject(signal.reason), { once: true });
    });
  };
  t.mock.method(globalThis, "fetch", async (url: string, init: RequestInit) => {
    if (init.method === "POST") {
      writes.push(url);
      assert.equal(JSON.parse(String(init.body)).mode, "cleanup");
      if (fault === "submit") return lost(init.signal);
      return Response.json({ job: { job_id: "one", status: "pending" } });
    }
    reads.push(url);
    assert.equal(init.method, "GET");
    if (fault === "all" || (fault === "status" && reads.length === 1)) return lost(init.signal);
    if (fault === "disconnect" && reads.length === 1) throw new TypeError("fetch failed");
    if (fault === "rejected") return Response.json({ error: "access denied" }, { status: 403 });
    return Response.json({ job: {
      job_id: fault === "wrong job" ? "another" : "one",
      status: fault === "failed" ? "failed" : "ready",
      error: fault === "failed" ? "cleanup refused" : null,
    } });
  });

  const client = Object.assign(new WorkerProtocolClient({ baseUrl: "https://hub.invalid" }), {
    claimNext: async () => ({ attempt_id: "probe", mode: "solver_headless", timeout_s: 1200,
      environment: { capabilities: [] } }),
    heartbeat: async () => ({ cancel_requested: false }),
    fetchPackage: async () => ({ files: {} }),
    postEvents: async () => {},
    completeAttempt: async () => {},
  });
  let message: string | null = null;
  let elapsed = -1;
  const runner = new WorkerRunnerLoop({
    client, workerId: "test", workerType: "runner-solver", capabilities: [],
    supportedModes: ["solver_headless"], logger: () => {},
    executor: async (ctx) => {
      const start = Date.now();
      try {
        await ctx.cleanupFullmagEphemeralDir({ checkoutId: "slot", ephemeralDir: "/tmp/example" });
      } catch (error) {
        message = (error as Error).message;
      }
      elapsed = Date.now() - start;
      return { status: "completed", verdict: "passed", solverCompleted: true, solverExitCode: 0 };
    },
  });
  const result = runner.runOnce();
  for (let i = 0; i < 90 && elapsed === -1; i++) {
    await new Promise<void>((resolve) => setImmediate(resolve));
    t.mock.timers.tick(250);
  }
  assert.ok(elapsed >= 0 && elapsed <= 20_000, "cleanup must finish within its own budget");
  assert.equal(await result, true);
  assert.deepEqual(writes, ["https://hub.invalid/api/workers/attempts/probe/provision"]);
  assert.ok(reads.every((url) => url === writes[0] + "/one"));
  return { elapsed, message, polls: reads.length };
}

for (const fault of ["status", "disconnect"] as const) {
  test("a lost cleanup read retries only the same job after " + fault, async (t) => {
    const r = await confirm(t, fault);
    assert.equal(r.message, null);
    assert.equal(r.polls, 2);
    assert.ok(r.elapsed < 10_000);
  });
}

for (const fault of ["submit", "all"] as const) {
  test("the overall cleanup deadline interrupts a stalled " + fault + " request", async (t) => {
    const r = await confirm(t, fault);
    assert.match(r.message ?? "", /Przekroczono czas/);
    assert.equal(r.elapsed, 20_000);
    if (fault === "submit") assert.equal(r.polls, 0);
    else assert.ok(r.polls > 1);
  });
}

for (const [fault, reason] of [
  ["rejected", /access denied/], ["failed", /cleanup refused/], ["wrong job", /identyfikator/i],
] as const) {
  test("cleanup cannot silently accept or retry " + fault, async (t) => {
    const r = await confirm(t, fault);
    assert.equal(r.polls, 1);
    assert.match(r.message ?? "", reason);
  });
}

test("cleanupFullmagEphemeralDir honors larger UI timeoutMs and WorkerRunnerLoop retries transient Hub timeouts", async (t) => {
  t.mock.timers.enable({ apis: ["Date", "setTimeout"] });
  t.mock.method(AbortSignal, "timeout", (ms: number) => {
    const controller = new AbortController();
    setTimeout(() => controller.abort(new DOMException("timeout", "TimeoutError")), ms);
    return controller.signal;
  });

  let eventCalls = 0;
  let stageCalls = 0;
  let completeCalls = 0;
  let pollCount = 0;
  t.mock.method(globalThis, "fetch", async (_url: string, init: RequestInit) => {
    if (init.method === "POST") {
      return Response.json({ job: { job_id: "ui-clean-1", status: "pending" } });
    }
    pollCount += 1;
    // Stay pending for 30s (> default 20s solver budget, < 60s UI override)
    if (pollCount < 120) {
      return Response.json({ job: { job_id: "ui-clean-1", status: "running", error: null } });
    }
    return Response.json({ job: { job_id: "ui-clean-1", status: "ready", error: null } });
  });

  const client = Object.assign(new WorkerProtocolClient({ baseUrl: "https://hub.invalid" }), {
    claimNext: async () => ({
      attempt_id: "probe-ui-retry",
      mode: "ui",
      timeout_s: 1200,
      environment: { capabilities: [] },
    }),
    heartbeat: async () => ({ cancel_requested: false }),
    fetchPackage: async () => ({ files: {} }),
    appendLogs: async () => {},
    postEvents: async () => {
      eventCalls += 1;
      if (eventCalls === 2) {
        throw new DOMException("timeout", "TimeoutError");
      }
    },
    updateStage: async () => {
      stageCalls += 1;
      if (stageCalls === 1) {
        throw Object.assign(new Error("HTTP 503"), { status: 503 });
      }
    },
    completeAttempt: async () => {
      completeCalls += 1;
      if (completeCalls === 1) {
        throw new DOMException("timeout", "TimeoutError");
      }
    },
  });

  let cleanupError: string | null = null;
  let done = false;
  const runner = new WorkerRunnerLoop({
    client,
    workerId: "test-ui",
    workerType: "runner-ui",
    capabilities: [],
    supportedModes: ["ui"],
    logger: () => {},
    executor: async (ctx) => {
      await ctx.emitEvent({ event_type: "ui.playwright_started", message: "start" });
      await ctx.updateStage("execution", "running");
      try {
        await ctx.cleanupFullmagEphemeralDir({
          checkoutId: "valid-slot-1",
          ephemeralDir: "/tmp/example",
          timeoutMs: 60_000,
        });
      } catch (err) {
        cleanupError = (err as Error).message;
      }
      return { status: "completed", verdict: "passed" };
    },
  });
  const runPromise = runner.runOnce().finally(() => {
    done = true;
  });
  for (let i = 0; i < 300 && !done; i += 1) {
    await new Promise<void>((resolve) => setImmediate(resolve));
    t.mock.timers.tick(250);
  }
  assert.equal(await runPromise, true);
  assert.equal(cleanupError, null);
  assert.ok(pollCount >= 120);
  assert.equal(eventCalls, 3); // 1 attempt.started + 1 timed-out ui.playwright_started + 1 retry
  assert.equal(stageCalls, 2); // 1 HTTP 503 + 1 retry
  assert.equal(completeCalls, 2); // 1 TimeoutError + 1 retry
});

test("WorkerRunnerLoop never overwrites a finished passed outcome with infra_error when completeAttempt exhausts retries", async (t) => {
  t.mock.timers.enable({ apis: ["Date", "setTimeout"] });
  const completions: Array<{ status?: string; verdict?: string }> = [];
  const logs: Array<Record<string, unknown>> = [];
  let uploadCalls = 0;

  const client = Object.assign(new WorkerProtocolClient({ baseUrl: "https://hub.invalid" }), {
    claimNext: async () => ({
      attempt_id: "probe-no-overwrite",
      mode: "ui",
      timeout_s: 1200,
      environment: { capabilities: [] },
    }),
    heartbeat: async () => ({ cancel_requested: false }),
    fetchPackage: async () => ({ files: {} }),
    appendLogs: async () => {},
    postEvents: async () => {},
    uploadArtifactStream: async () => {
      uploadCalls += 1;
      if (uploadCalls === 1) {
        throw new Error("Artifact upload timed out.");
      }
      return { artifact_id: "art_1" } as never;
    },
    completeAttempt: async (_id: string, body: { status?: string; verdict?: string }) => {
      completions.push({ status: body.status, verdict: body.verdict });
      throw new DOMException("Hub frozen", "TimeoutError");
    },
  });

  let done = false;
  const runner = new WorkerRunnerLoop({
    client,
    workerId: "test-ui",
    workerType: "runner-ui",
    capabilities: [],
    supportedModes: ["ui"],
    logger: (entry) => logs.push(entry),
    executor: async (ctx) => {
      const artifactPath = `${ctx.outputDir}/probe.bin`;
      const fs = await import("node:fs");
      fs.writeFileSync(artifactPath, "ok");
      await ctx.uploadFile("probe.bin", artifactPath, "application/octet-stream");
      return { status: "completed", verdict: "passed", targetConfirmedStopped: true };
    },
  });

  const runPromise = runner.runOnce().finally(() => {
    done = true;
  });
  for (let i = 0; i < 200 && !done; i += 1) {
    await new Promise<void>((resolve) => setImmediate(resolve));
    t.mock.timers.tick(500);
  }
  assert.equal(await runPromise, true);
  assert.equal(uploadCalls, 2); // 1 Artifact upload timed out + 1 retry
  assert.equal(completions.length, 4); // 4 attempts of passed completion, NEVER a 5th infra_error fallback
  assert.ok(completions.every((c) => c.status === "completed" && c.verdict === "passed"));
  assert.ok(logs.some((entry) => entry.event === "testlab.worker.complete_attempt_failed"));
  assert.ok(!logs.some((entry) => entry.event === "testlab.worker.attempt_exception"));
});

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

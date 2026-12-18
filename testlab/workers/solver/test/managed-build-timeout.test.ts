import assert from "node:assert/strict";
import { test, type TestContext } from "node:test";

import { WorkerProtocolClient } from "@testlab/worker-common";
import { WorkerRunnerLoop, type AttemptExecutionContext } from "../../common/src/runner.ts";

const commit = "b".repeat(40);
const minute = 60_000;
const ready = { job_id: "job", status: "ready", result: { backend_api_url: "http://backend", target_url: "http://frontend" } };

async function run(t: TestContext, options: {
  mode?: "solver_headless" | "ui";
  buildMs?: number;
  executeMs?: number;
  timeoutSeconds?: number;
  oracle?: "adapter" | "spec";
  noProvision?: boolean;
  unpinned?: boolean;
  needsFrontend?: boolean;
  wrongJob?: boolean;
  cancelled?: boolean;
  cancelDuringBuild?: boolean;
  progress?: ("pending" | "running")[];
  repeat?: boolean;
  leaseTtlS?: number;
  backendOnly?: boolean;
  readFailures?: (number | "fetch")[];
  admissionFailures?: ("offline" | "proxy" | "lost" | "fetch")[];
  warmupMs?: number;
  repeatWarmup?: boolean;
}) {
  t.mock.timers.enable({ apis: options.cancelDuringBuild ? ["setTimeout", "setInterval"] : ["setTimeout"] });
  let polls = 0;
  const result = {
    starts: 0, requests: 0, verdict: "", cause: "", afterBuild: false,
    claimTtl: 0, renewals: [] as number[],
  };
  let context: AttemptExecutionContext;
  const client = {
    claimNext: async ({ lease_ttl_s }: { lease_ttl_s: number }) => {
      result.claimTtl = lease_ttl_s;
      const mode = options.mode ?? "solver_headless";
      return {
        attempt_id: "static-fields", mode, timeout_s: options.timeoutSeconds ?? 1200,
        execution_adapter: mode === "ui" ? "playwright_ui" : options.oracle === "adapter" ? "mumax3_oracle" : "fullmag_solver",
        requested_solver_spec: mode === "ui" ? null : { engine: options.oracle === "spec" ? "mumax3" : "fullmag" },
        requested_commit_sha: options.unpinned ? null : commit,
        target_checkout: options.noProvision && !options.oracle ? null : "master",
        environment: { capabilities: options.oracle || mode === "ui" ? ["fullmag-checkout-provision"] : [] },
      };
    },
    heartbeat: async (_id: string, { lease_ttl_s }: { lease_ttl_s: number }) => {
      result.renewals.push(lease_ttl_s);
      return { cancel_requested: options.cancelled || (options.cancelDuringBuild && polls > 0) };
    },
    fetchPackage: async () => ({ files: {} }),
    postEvents: async () => {},
    appendLogs: async () => {},
    requestProvision: async () => {
      result.requests++;
      const failure = options.admissionFailures?.[result.requests - 1];
      if (failure) {
        if (failure === "fetch") throw new TypeError("fetch failed");
        if (failure === "offline") setImmediate(() => t.mock.timers.tick(5000));
        throw Object.assign(new Error("Hub unavailable"), {
          status: failure === "lost" ? 409 : 503,
          body: { code: failure === "proxy" ? "UNAVAILABLE" : "PROVISIONER_OFFLINE" },
        });
      }
      return { job_id: "job", status: "pending" };
    },
    getProvisionJob: async (_id: string, jobId: string) => {
      assert.equal(jobId, "job");
      polls++;
      t.mock.timers.tick(options.buildMs ?? 0);
      const failure = options.readFailures?.[polls - 1];
      if (failure) {
        if (failure !== 409) setImmediate(() => t.mock.timers.tick(5000));
        if (failure === "fetch") throw new TypeError("fetch failed");
        throw Object.assign(new Error("Hub unavailable"), { status: failure });
      }
      const status = options.progress?.[polls - 1];
      if (status && !context.signal.aborted) {
        setImmediate(() => t.mock.timers.tick(5000));
        return { job_id: "job", status };
      }
      return options.wrongJob ? { ...ready, job_id: "other" } : ready;
    },
    completeAttempt: async (_id: string, value: { verdict: string }) => {
      result.verdict = value.verdict;
      result.cause = context.signal.reason?.message ?? "";
    },
  };
  const mode = options.mode ?? "solver_headless";
  const loop = new WorkerRunnerLoop({
    client, workerId: "test", workerType: mode === "ui" ? "runner-ui" : "runner-solver", capabilities: [],
    supportedModes: [mode], logger: () => {}, leaseTtlS: options.leaseTtlS,
    executor: async (ctx) => {
      context = ctx;
      const checkout = {
        checkoutId: "master",
        needsFrontend: options.needsFrontend ?? (mode === "ui"),
      };
      if (options.backendOnly) {
        await ctx.executeFullmagBackendPython!({
          checkoutId: "master", scriptRelPath: "test.py", files: [], env: {}, timeoutS: 43200,
        });
      } else if (!options.noProvision) {
        await ctx.provisionFullmagCheckout(checkout);
        result.afterBuild = true;
        if (options.repeat) await ctx.provisionFullmagCheckout(checkout);
      }
      if (options.warmupMs !== undefined && ctx.runWithWarmupBudget) {
        await ctx.runWithWarmupBudget(async () => {
          t.mock.timers.tick(options.warmupMs!);
        });
        if (options.repeatWarmup) {
          await ctx.runWithWarmupBudget(async () => {
            t.mock.timers.tick(options.warmupMs!);
          });
        }
      }
      result.starts++;
      t.mock.timers.tick(options.executeMs ?? 0);
      return { status: "completed", verdict: "passed", solverCompleted: true, solverExitCode: 0 };
    },
  });
  assert.equal(await loop.runOnce(), true);
  // Drain a scheduled clock tick even if the last rejection was terminal.
  if (options.admissionFailures) await new Promise<void>((resolve) => setImmediate(resolve));
  return { ...result, polls };
}

test("solver claim and first heartbeat reserve the same 30 minute window", async (t) => {
  const result = await run(t, { buildMs: 16_000 });
  assert.equal(result.claimTtl, 1800);
  assert.deepEqual(result.renewals, [1800]);
});

test("an explicit shorter lease applies to both claim and renewal", async (t) => {
  const result = await run(t, { leaseTtlS: 90 });
  assert.equal(result.claimTtl, 90);
  assert.deepEqual(result.renewals, [90]);
});

test("an explicit pre-admission offline reply can recover without duplicating a build", async (t) => {
  const result = await run(t, { admissionFailures: ["offline", "offline"] });
  assert.equal(result.verdict, "passed");
  assert.equal(result.requests, 3);
  assert.equal(result.polls, 1);
  assert.equal(result.starts, 1);
});

for (const failure of ["proxy", "fetch", "lost"] as const) {
  test("never replay checkout POST on " + failure, async (t) => {
    const result = await run(t, { admissionFailures: [failure] });
    assert.equal(result.requests, 1);
    assert.equal(result.polls, 0);
    assert.equal(result.starts, 0);
  });
}

test("checkout admission stops retrying after twelve five-second waits", async (t) => {
  const result = await run(t, { admissionFailures: Array(20).fill("offline") });
  assert.equal(result.requests, 13);
  assert.equal(result.polls, 0);
  assert.equal(result.starts, 0);
});

test("never replay the execution POST even if the provisioner is offline", async (t) => {
  const result = await run(t, { admissionFailures: ["offline"], backendOnly: true });
  assert.equal(result.requests, 1);
  assert.equal(result.starts, 0);
});

test("transient Hub errors retry only the same checkout status read", async (t) => {
  const result = await run(t, { readFailures: [502, "fetch", 504] });
  assert.equal(result.verdict, "passed");
  assert.equal(result.requests, 1);
  assert.equal(result.polls, 4);
  assert.equal(result.starts, 1);
});

test("a transient execution read never submits a second computation", async (t) => {
  const result = await run(t, { backendOnly: true, readFailures: [503, "fetch"] });
  assert.equal(result.verdict, "passed");
  assert.equal(result.requests, 1);
  assert.equal(result.polls, 3);
});

test("a lost lease is not retried as a temporary error", async (t) => {
  const result = await run(t, { readFailures: [409] });
  assert.equal(result.polls, 1);
  assert.equal(result.starts, 0);
});

test("an expired checkout deadline interrupts retries", async (t) => {
  const result = await run(t, { readFailures: [503], buildMs: 8 * 60 * minute - 100 });
  assert.equal(result.polls, 1);
  assert.equal(result.cause, "CHECKOUT_BUILD_TIMED_OUT");
  assert.equal(result.starts, 0);
});

test("a cold managed checkout can take hours without consuming solver time", async (t) => {
  const result = await run(t, { buildMs: 135 * minute, executeMs: 20 * minute - 1 });
  assert.equal(result.verdict, "passed");
  assert.equal(result.starts, 1);
});

test("even a warm checkout grants only the declared solver time", async (t) => {
  const result = await run(t, { buildMs: 100, executeMs: 20 * minute });
  assert.equal(result.verdict, "timed_out");
  assert.equal(result.cause, "ATTEMPT_TIMED_OUT");
});

test("a first response after the unclaimed checkout deadline cannot start a solver", async (t) => {
  const result = await run(t, { buildMs: 8 * 60 * minute });
  assert.equal(result.verdict, "timed_out");
  assert.equal(result.cause, "CHECKOUT_BUILD_TIMED_OUT");
  assert.equal(result.afterBuild, false);
  assert.equal(result.starts, 0);
});

test("an operator cancellation before setup cannot submit a build", async (t) => {
  const result = await run(t, { cancelled: true });
  assert.equal(result.verdict, "cancelled");
  assert.equal(result.requests, 0);
});

test("a heartbeat cancellation during build wins over a concurrent ready response", async (t) => {
  const result = await run(t, { cancelDuringBuild: true, buildMs: 16_000 });
  assert.equal(result.verdict, "cancelled");
  assert.equal(result.starts, 0);
  assert.equal(result.cause, "ATTEMPT_CANCELLED_BY_OPERATOR");
});

test("building the toolchain before publishing the backend leaves the full solver interval", async (t) => {
  const result = await run(t, {
    progress: ["running", "running"], buildMs: 400 * minute - 4_000, executeMs: 20 * minute - 1,
  });
  assert.equal(result.verdict, "passed");
  assert.equal(result.starts, 1);
});

test("claimed build time cannot leak into solver execution", async (t) => {
  const result = await run(t, {
    progress: ["running"], buildMs: 300 * minute, executeMs: 20 * minute,
  });
  assert.equal(result.verdict, "timed_out");
  assert.equal(result.cause, "ATTEMPT_TIMED_OUT");
  assert.equal(result.starts, 1);
});

test("a frontend request cannot claim the cold solver build allowance", async (t) => {
  const result = await run(t, { needsFrontend: true, progress: ["running"], buildMs: 21 * minute });
  assert.equal(result.verdict, "timed_out");
  assert.equal(result.cause, "ATTEMPT_TIMED_OUT");
  assert.equal(result.starts, 0);
});

test("an unclaimed checkout still expires after eight hours", async (t) => {
  const result = await run(t, { progress: ["pending"], buildMs: 4 * 60 * minute });
  assert.equal(result.verdict, "timed_out");
  assert.equal(result.cause, "CHECKOUT_BUILD_TIMED_OUT");
  assert.equal(result.starts, 0);
});

test("progress cannot extend the twenty-hour deadline measured from the first request", async (t) => {
  const result = await run(t, { progress: ["running", "running", "running"], buildMs: 5 * 60 * minute });
  assert.equal(result.polls, 4);
  assert.equal(result.verdict, "timed_out");
  assert.equal(result.cause, "CHECKOUT_BUILD_TIMED_OUT");
  assert.equal(result.starts, 0);
});

test("an unrelated provision result cannot start the solver", async (t) => {
  const result = await run(t, { wrongJob: true });
  assert.equal(result.verdict, "infra_error");
  assert.equal(result.starts, 0);
});

test("a second checkout cannot renew the managed build budget", async (t) => {
  const result = await run(t, { repeat: true, buildMs: 30 * minute });
  assert.equal(result.afterBuild, true);
  assert.equal(result.starts, 0);
});

for (const oracle of ["adapter", "spec"] as const) {
  test(`pinned MuMax3 (${oracle}) gets twelve hours without the Fullmag checkout allowance`, async (t) => {
    const result = await run(t, {
      oracle, noProvision: true, timeoutSeconds: 43_200, executeMs: 12 * 60 * minute,
    });
    assert.equal(result.requests, 0);
    assert.equal(result.verdict, "timed_out");
    assert.equal(result.cause, "ATTEMPT_TIMED_OUT");
  });
}

test("a day-long solver keeps its whole budget after cold provisioning", async (t) => {
  const result = await run(t, {
    buildMs: 135 * minute, timeoutSeconds: 86_400, executeMs: 24 * 60 * minute - 1,
  });
  assert.equal(result.verdict, "passed");
});

test("an ordinary solver without checkout retains its original timeout", async (t) => {
  const result = await run(t, { noProvision: true, executeMs: 20 * minute });
  assert.equal(result.verdict, "timed_out");
});

test("an unpinned checkout retains the existing bounded allowance", async (t) => {
  const result = await run(t, { unpinned: true, buildMs: 40 * minute });
  assert.equal(result.verdict, "timed_out");
  assert.equal(result.cause, "ATTEMPT_TIMED_OUT");
});

test("UI worker claim and first heartbeat reserve the same 30 minute window", async (t) => {
  const result = await run(t, { mode: "ui", buildMs: 16_000 });
  assert.equal(result.claimTtl, 1800);
  assert.deepEqual(result.renewals, [1800]);
});

test("a cold managed UI checkout can take hours without consuming UI test time", async (t) => {
  const result = await run(t, {
    mode: "ui", timeoutSeconds: 240, buildMs: 135 * minute, executeMs: 240_000 - 1,
  });
  assert.equal(result.verdict, "passed");
  assert.equal(result.starts, 1);
});

test("even a warm UI checkout grants only the declared UI test time", async (t) => {
  const result = await run(t, {
    mode: "ui", timeoutSeconds: 240, buildMs: 100, executeMs: 240_000,
  });
  assert.equal(result.verdict, "timed_out");
  assert.equal(result.cause, "ATTEMPT_TIMED_OUT");
  assert.equal(result.starts, 1);
});

test("transient Hub errors retry only the same UI checkout status read", async (t) => {
  const result = await run(t, { mode: "ui", timeoutSeconds: 240, readFailures: [502, "fetch", 504] });
  assert.equal(result.verdict, "passed");
  assert.equal(result.requests, 1);
  assert.equal(result.polls, 4);
  assert.equal(result.starts, 1);
});

test("a pinned UI checkout recovers from explicit pre-admission offline replies", async (t) => {
  const result = await run(t, { mode: "ui", timeoutSeconds: 240, admissionFailures: ["offline"] });
  assert.equal(result.verdict, "passed");
  assert.equal(result.requests, 2);
  assert.equal(result.polls, 1);
  assert.equal(result.starts, 1);
});

test("a headless checkout request on a UI attempt cannot claim the cold UI build allowance", async (t) => {
  const result = await run(t, {
    mode: "ui", needsFrontend: false, timeoutSeconds: 240, progress: ["running"], buildMs: 25 * minute,
  });
  assert.equal(result.verdict, "timed_out");
  assert.equal(result.cause, "ATTEMPT_TIMED_OUT");
  assert.equal(result.starts, 0);
});

test("UI heartbeat renewal runs every 15s with 30m lease and cancels mid-build on operator request", async (t) => {
  const result = await run(t, { mode: "ui", cancelDuringBuild: true, buildMs: 16_000 });
  assert.equal(result.verdict, "cancelled");
  assert.equal(result.starts, 0);
  assert.equal(result.cause, "ATTEMPT_CANCELLED_BY_OPERATOR");
  assert.equal(result.claimTtl, 1800);
  assert.ok(result.renewals.length >= 2 && result.renewals.every((ttl) => ttl === 1800));
});

test("an unpinned UI checkout retains the existing bounded allowance", async (t) => {
  const timedOut = await run(t, { mode: "ui", unpinned: true, timeoutSeconds: 240, buildMs: 25 * minute });
  assert.equal(timedOut.verdict, "timed_out");
  assert.equal(timedOut.cause, "ATTEMPT_TIMED_OUT");
});

test("an unpinned UI checkout does not retry pre-admission offline replies", async (t) => {
  const offline = await run(t, { mode: "ui", unpinned: true, timeoutSeconds: 240, admissionFailures: ["offline"] });
  assert.equal(offline.requests, 1);
  assert.equal(offline.verdict, "infra_error");
});

test("cold UI frontend warmup gets a bounded 15-minute window without consuming Stage 3 test timeout", async (t) => {
  const ok = await run(t, {
    mode: "ui",
    timeoutSeconds: 120,
    buildMs: 100,
    warmupMs: 10 * minute,
    executeMs: 120_000 - 1,
  });
  assert.equal(ok.verdict, "passed");
  assert.equal(ok.starts, 1);
});

test("Stage 3 UI execution still times out at declared timeout_s after frontend warmup", async (t) => {
  const stage3Over = await run(t, {
    mode: "ui",
    timeoutSeconds: 120,
    buildMs: 100,
    warmupMs: 10 * minute,
    executeMs: 120_000,
  });
  assert.equal(stage3Over.verdict, "timed_out");
  assert.equal(stage3Over.cause, "ATTEMPT_TIMED_OUT");
});

test("UI frontend warmup caps at 15 minutes", async (t) => {
  const warmupOver = await run(t, {
    mode: "ui",
    timeoutSeconds: 120,
    buildMs: 100,
    warmupMs: 15 * minute,
  });
  assert.equal(warmupOver.verdict, "timed_out");
  assert.equal(warmupOver.cause, "FRONTEND_WARMUP_TIMED_OUT");
});

test("UI frontend warmup budget cannot be claimed twice", async (t) => {
  const repeated = await run(t, {
    mode: "ui",
    timeoutSeconds: 120,
    buildMs: 100,
    warmupMs: 10 * minute,
    repeatWarmup: true,
  });
  assert.equal(repeated.verdict, "timed_out");
  assert.equal(repeated.cause, "ATTEMPT_TIMED_OUT");
});

test("solver headless mode cannot claim the UI frontend warmup budget", async (t) => {
  const solverNoWarmup = await run(t, {
    mode: "solver_headless",
    timeoutSeconds: 120,
    buildMs: 100,
    warmupMs: 10 * minute,
  });
  assert.equal(solverNoWarmup.verdict, "timed_out");
  assert.equal(solverNoWarmup.cause, "ATTEMPT_TIMED_OUT");
});

test("72-hour multi-day solver run receives its full timeout_s budget after a cold build", async (t) => {
  const ok72h = await run(t, {
    buildMs: 135 * minute,
    timeoutSeconds: 259_200,
    executeMs: 72 * 60 * minute - 1,
  });
  assert.equal(ok72h.verdict, "passed");
  assert.equal(ok72h.starts, 1);
});

test("WorkerProtocolClient enforces a bounded per-request timeout on hung fetch sockets", async (t) => {
  t.mock.method(globalThis, "fetch", (_url: string, init?: RequestInit) => {
    assert.ok(init?.signal, "requestJson must pass a bounded AbortSignal to fetch");
    return new Promise<never>((_resolve, reject) => {
      init.signal!.addEventListener("abort", () => reject(init.signal!.reason), { once: true });
    });
  });
  const client = new WorkerProtocolClient({
    baseUrl: "https://hub.invalid",
    requestTimeoutMs: 40,
  });
  const t0 = Date.now();
  await assert.rejects(
    () =>
      client.appendLogs("att-hung", {
        worker_id: "w-1",
        lease_token: "tok",
        lease_generation: 1,
        lines: [{ stage_key: "execution", stream: "stdout", line: "hi", created_at: new Date().toISOString() }],
      }),
    /timed out after 40 ms/,
  );
  assert.ok(Date.now() - t0 < 1000);
});

test("readManagedJob retries transient WorkerProtocolClient TimeoutError without failing a managed checkout", async (t) => {
  let getCalls = 0;
  t.mock.method(globalThis, "fetch", (url: string, init?: RequestInit) => {
    if (init?.method === "POST" && url.endsWith("/provision")) {
      return Promise.resolve(Response.json({ job: { job_id: "job-real", status: "pending" } }));
    }
    if (init?.method === "GET" && url.endsWith("/provision/job-real")) {
      getCalls += 1;
      if (getCalls === 1) {
        return new Promise<never>((_resolve, reject) => {
          init.signal?.addEventListener("abort", () => reject(init.signal!.reason), { once: true });
        });
      }
      return Promise.resolve(
        Response.json({
          job: {
            job_id: "job-real",
            status: "ready",
            result: { backend_api_url: "http://backend", target_url: "http://frontend" },
          },
        }),
      );
    }
    return Promise.resolve(Response.json({}));
  });

  let completedVerdict = "";
  const client = Object.assign(
    new WorkerProtocolClient({ baseUrl: "https://hub.invalid", requestTimeoutMs: 30 }),
    {
      claimNext: async () => ({
        attempt_id: "att-real-timeout",
        mode: "ui" as const,
        timeout_s: 120,
        execution_adapter: "playwright_ui",
        requested_solver_spec: null,
        requested_commit_sha: commit,
        target_checkout: "master",
        environment: { capabilities: ["fullmag-checkout-provision"] },
      }),
      heartbeat: async () => ({ cancel_requested: false }),
      fetchPackage: async () => ({ files: {} }),
      postEvents: async () => [],
      appendLogs: async () => [],
      completeAttempt: async (_id: string, body: { verdict?: string }) => {
        completedVerdict = body.verdict ?? "";
        return {} as never;
      },
    },
  );

  const loop = new WorkerRunnerLoop({
    client: client as never,
    workerId: "w-real",
    workerType: "runner-ui",
    capabilities: [],
    supportedModes: ["ui"],
    logger: () => {},
    executor: async (ctx) => {
      const target = await ctx.provisionFullmagCheckout({ checkoutId: "master", needsFrontend: true });
      assert.equal(target.targetUrl, "http://frontend");
      return { status: "completed", verdict: "passed" };
    },
  });
  assert.equal(await loop.runOnce(), true);
  assert.equal(getCalls, 2);
  assert.equal(completedVerdict, "passed");
});

test("runRepoSuite forwards timeout_s and retries transient provision-job reads", async () => {
  let sentTimeoutS: number | undefined;
  let getCalls = 0;
  let completedVerdict = "";
  const client = {
    claimNext: async () => ({
      attempt_id: "att-repo-suite",
      mode: "solver_headless" as const,
      timeout_s: 7200,
      execution_adapter: "fullmag_solver",
      requested_solver_spec: null,
      requested_commit_sha: commit,
      target_checkout: "master",
      environment: { capabilities: ["repo-suite"] },
    }),
    heartbeat: async () => ({ cancel_requested: false }),
    fetchPackage: async () => ({ files: {} }),
    postEvents: async () => [],
    appendLogs: async () => [],
    requestProvision: async (_attemptId: string, body: { timeout_s?: number }) => {
      sentTimeoutS = body.timeout_s;
      return { job_id: "job-suite", status: "pending" };
    },
    getProvisionJob: async () => {
      getCalls += 1;
      if (getCalls === 1) {
        throw Object.assign(new Error("transient 502"), { status: 502 });
      }
      return {
        job_id: "job-suite",
        status: "ready",
        result: {
          checkout_id: "master",
          branch: "master",
          commit_sha: commit,
          dirty: false,
          exit_code: 0,
          duration_ms: 42,
          cases: [],
        },
      };
    },
    completeAttempt: async (_id: string, body: { verdict?: string }) => {
      completedVerdict = body.verdict ?? "";
      return {} as never;
    },
  };
  const loop = new WorkerRunnerLoop({
    client: client as never,
    workerId: "w-suite",
    workerType: "runner-solver",
    capabilities: [],
    supportedModes: ["solver_headless"],
    logger: () => {},
    executor: async (ctx) => {
      const res = await ctx.runRepoSuite({
        checkoutId: "master",
        repoSuiteKey: "python-contracts",
        timeoutS: 7200,
      });
      assert.equal(res.exitCode, 0);
      return { status: "completed", verdict: "passed", solverCompleted: true, solverExitCode: 0 };
    },
  });
  assert.equal(await loop.runOnce(), true);
  assert.equal(sentTimeoutS, 7200);
  assert.equal(getCalls, 2);
  assert.equal(completedVerdict, "passed");
});

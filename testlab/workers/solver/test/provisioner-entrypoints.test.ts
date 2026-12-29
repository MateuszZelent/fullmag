import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const server = new URL("../../../adapters/fullmag-provisioner/server.mjs", import.meta.url);
const wrapper = new URL("../../../deploy/remote-runner/start-provisioner.mjs", import.meta.url);

function isolatedProvisionerEnv(temp: string) {
  // PATH alone cannot isolate os.homedir() or the sibling worktree directory.
  const repo = path.join(temp, "fullmag");
  mkdirSync(path.join(repo, "scripts"), { recursive: true });
  writeFileSync(path.join(repo, "scripts", "docker_dev.py"), "");
  return {
    PATH: "", HOME: temp, USERPROFILE: temp,
    FULLMAG_MAIN_REPO: repo,
    FULLMAGVALID_NETWORK_STATE_FILE: path.join(temp, "attachments.json"),
  };
}

test("both provisioner entry points send a heartbeat and parser imports stay idle", () => {
  const temp = mkdtempSync(path.join(os.tmpdir(), "provisioner-entrypoints-"));
  try {
    const preload = path.join(temp, "stub.mjs");
    const envFile = path.join(temp, "runner.env");
    const hub = "https://hub.invalid";
    const token = "test-fixture";
    writeFileSync(envFile, `FULLMAGVALID_HUB_URL=${hub}\nFULLMAGVALID_PROVISIONER_TOKEN=${token}\n`);
    writeFileSync(preload, `
      import childProcess from "node:child_process";
      import { writeSync } from "node:fs";
      import { syncBuiltinESMExports } from "node:module";
      childProcess.execFileSync = () => {
        if (process.env.PARSER_IMPORT) process.exit(90);
        return "";
      };
      childProcess.spawn = () => { process.exit(91); };
      syncBuiltinESMExports();
      globalThis.fetch = async (url, init) => {
        if (process.env.PARSER_IMPORT) process.exit(92);
        writeSync(1, JSON.stringify({url, method: init.method, auth: init.headers.Authorization, body: JSON.parse(init.body)}) + "\\n");
        process.exit(0);
      };
    `);
    const env = {
      ...isolatedProvisionerEnv(temp),
      FMV_RUNNER_ENV_FILE: envFile,
      FMV_PROVISIONER_ENV_FILE: path.join(temp, "absent.env"),
      FULLMAGVALID_NODE_ID: "test-node",
    };
    for (const entry of [server, wrapper]) {
      const stdout = execFileSync(process.execPath, ["--import", preload, fileURLToPath(entry)], {
        env: entry === server ? { ...env, FULLMAGVALID_HUB_URL: hub, FULLMAGVALID_PROVISIONER_TOKEN: token } : env,
        encoding: "utf8", timeout: 5000,
      });
      const heartbeat = JSON.parse(stdout.trim().split("\n").at(-1) || "null");
      assert.ok(heartbeat, `Missing heartbeat from ${fileURLToPath(entry)}`);
      assert.equal(heartbeat.url, hub + "/api/provisioner/heartbeat");
      assert.equal(heartbeat.method, "POST");
      assert.equal(heartbeat.auth, "Bearer " + token);
      assert.equal(heartbeat.body.node_id, "test-node");
      assert.deepEqual(heartbeat.body.checkouts, []);
    }
    const imported = execFileSync(process.execPath, [
      "--import", preload, "--input-type=module", "--eval",
      `import { parseNvidiaSmiGpuList } from ${JSON.stringify(server.href)}; console.log(parseNvidiaSmiGpuList("0,GPU-a,Card,1024")[0].uuid);`,
    ], { env: { ...env, PARSER_IMPORT: "1" }, encoding: "utf8", timeout: 5000 });
    assert.equal(imported.trim(), "GPU-a");
  } finally {
    rmSync(temp, { recursive: true, force: true });
  }
});

test("provisioner keeps sending heartbeats while a long docker_dev.py build is running", () => {
  const temp = mkdtempSync(path.join(os.tmpdir(), "provisioner-heartbeat-build-"));
  try {
    const preload = path.join(temp, "stub-build.mjs");
    const envFile = path.join(temp, "runner.env");
    const hub = "https://hub.invalid";
    const token = "test-fixture";
    writeFileSync(envFile, `FULLMAGVALID_HUB_URL=${hub}\nFULLMAGVALID_PROVISIONER_TOKEN=${token}\n`);
    writeFileSync(preload, `
      import childProcess from "node:child_process";
      import { EventEmitter } from "node:events";
      import { writeSync } from "node:fs";
      import { syncBuiltinESMExports } from "node:module";
      let heartbeatsDuringBuild = 0;
      let buildActive = false;
      let claimed = false;
      childProcess.execFileSync = (_cmd, args) => {
        if (Array.isArray(args) && args.includes("worktree") && args.includes("list")) {
          return "worktree " + process.env.FULLMAG_MAIN_REPO + "\\nHEAD 1111111111111111111111111111111111111111\\nbranch refs/heads/master\\n";
        }
        return "";
      };
      childProcess.execFile = (cmd, args, _opts, done) => {
        setImmediate(() => done(null, childProcess.execFileSync(cmd, args), ""));
      };
      childProcess.spawn = () => {
        buildActive = true;
        const child = new EventEmitter();
        child.stdout = new EventEmitter();
        child.stderr = new EventEmitter();
        setTimeout(() => {
          buildActive = false;
          child.emit("close", 1);
        }, 900);
        return child;
      };
      syncBuiltinESMExports();
      globalThis.fetch = async (url) => {
        if (url.endsWith("/api/provisioner/heartbeat")) {
          if (buildActive) {
            heartbeatsDuringBuild += 1;
            if (heartbeatsDuringBuild >= 2) {
              writeSync(1, JSON.stringify({ heartbeatsDuringBuild }) + "\\n");
              process.exit(0);
            }
          }
          return new Response(JSON.stringify({ ok: true }), { status: 200, headers: { "content-type": "application/json" } });
        }
        if (url.endsWith("/api/provisioner/claim")) {
          if (!claimed) {
            claimed = true;
            return new Response(
              JSON.stringify({
                job: {
                  job_id: "prov_hb_test",
                  attempt_id: "att_hb_test",
                  worker_id: "runner-solver-1",
                  checkout_id: "master",
                  mode: "rebuild",
                  needs_frontend: false,
                },
              }),
              { status: 200, headers: { "content-type": "application/json" } },
            );
          }
          return new Response(JSON.stringify({ job: null }), { status: 200, headers: { "content-type": "application/json" } });
        }
        return new Response(JSON.stringify({ ok: true }), { status: 200, headers: { "content-type": "application/json" } });
      };
    `);
    const stdout = execFileSync(process.execPath, ["--import", preload, fileURLToPath(server)], {
      env: {
        ...isolatedProvisionerEnv(temp),
        FULLMAGVALID_HUB_URL: hub,
        FULLMAGVALID_PROVISIONER_TOKEN: token,
        FULLMAGVALID_NODE_ID: "test-node",
        FULLMAG_PROVISIONER_HEARTBEAT_MS: "200",
        FULLMAG_PROVISIONER_POLL_MS: "50",
      },
      encoding: "utf8",
      timeout: 5000,
    });
    const parsed = JSON.parse(stdout.trim().split("\n").at(-1) || "null");
    assert.ok(parsed && parsed.heartbeatsDuringBuild >= 2, `Expected >=2 heartbeats during build, got: ${stdout}`);
  } finally {
    rmSync(temp, { recursive: true, force: true });
  }
});

test("a delayed Git status cannot block renewal of a provisioner job", () => {
  const script = `
    import childProcess from "node:child_process";
    import { syncBuiltinESMExports } from "node:module";
    import { writeSync } from "node:fs";
    const sha = "1".repeat(40);
    let releaseStatus, renewals = 0, leaseTtl;
    const syncGit = [];
    function inventory(cmd, args) {
      if (cmd === "git" && args.includes("worktree")) {
        return "worktree " + process.cwd() + "\\nHEAD " + sha + "\\nbranch refs/heads/master\\n";
      }
      return "";
    }
    childProcess.execFileSync = (cmd, args) => {
      if (cmd === "git") syncGit.push(args[2]);
      return inventory(cmd, args);
    };
    childProcess.execFile = (cmd, args, opts, done) => {
      const finish = () => done(null, inventory(cmd, args), "");
      if (cmd === "git" && args.includes("status")) releaseStatus = finish;
      else setImmediate(finish);
    };
    syncBuiltinESMExports();
    const { executeBuildUpOrExecJob } = await import(${JSON.stringify(server.href)});
    const safety = setTimeout(() => process.exit(91), 2500);
    try {
      await executeBuildUpOrExecJob({
        job_id: "prov_inventory", checkout_id: "unknown", claimed_by: "prov-eos",
      }, {
        repoDir: process.cwd(), nodeId: "eos", jobHeartbeatMs: 20,
        portalRequest: async (route, body) => {
          if (route === "/api/provisioner/jobs/prov_inventory/heartbeat" &&
              body.claimed_by === "prov-eos" && releaseStatus) {
            leaseTtl = body.lease_ttl_s;
            renewals++;
            releaseStatus();
            releaseStatus = null;
          }
          return { status: 200, data: { ok: true } };
        },
      });
    } catch (error) {
      if (!error.message.includes("unknown")) throw error;
    } finally {
      clearTimeout(safety);
    }
    writeSync(1, JSON.stringify({ renewals, syncGit, leaseTtl }));
  `;
  const result = execFileSync(process.execPath, ["--input-type=module", "--eval", script], {
    env: { PATH: "" }, encoding: "utf8", timeout: 5000,
  });
  assert.deepEqual(JSON.parse(result), { renewals: 1, syncGit: [], leaseTtl: 1800 });
});

test("snapshot refresh never holds up claims and coalesces overlapping scans", () => {
  const temp = mkdtempSync(path.join(os.tmpdir(), "provisioner-remote-"));
  try {
    const script = `
      import childProcess from "node:child_process";
      import { syncBuiltinESMExports } from "node:module";
      import { writeSync } from "node:fs";
      const head = "b".repeat(40), base = "a".repeat(40);
      let scans = 0, pending, claim = false, tick, worktrees = 0, startupScans;
      const interval = globalThis.setInterval;
      globalThis.setInterval = (fn, delay, ...args) => {
        if (delay === 60000) tick ??= fn;
        return interval(fn, delay, ...args);
      };
      childProcess.execFileSync = () => "";
      childProcess.execFile = (cmd, args, _opts, done) => {
        if (args.includes("worktree")) worktrees++;
        if (args.includes("ls-remote")) {
          scans++;
          pending = () => done(null, head + " refs/heads/master\\n", "");
          return;
        }
        const stdout = args.includes("rev-list") ? "0 2" : args.includes("diff") ? "testlab/README.md\\n" : "";
        setImmediate(() => done(null, stdout, ""));
      };
      syncBuiltinESMExports();
      globalThis.fetch = async (url, init) => {
        const input = JSON.parse(init.body);
        if (url.endsWith("/heartbeat")) startupScans ??= worktrees;
        if (url.endsWith("/claim") && pending) {
          claim = true;
          tick();
          pending();
          pending = null;
        }
        if (url.endsWith("/remote-snapshot")) {
          if (input.refs) return Response.json({ missing_diffs: [{ base_sha: base, head_sha: head }] });
          writeSync(1, JSON.stringify({ startupScans, claim, scans, diff: input.diffs[0] }) + "\\n");
          process.exit(0);
        }
        return Response.json({ ok: true });
      };
      const { runProvisioner } = await import(${JSON.stringify(server.href)});
      await runProvisioner();
    `;
    const output = execFileSync(process.execPath, ["--input-type=module", "--eval", script], {
      env: {
        ...isolatedProvisionerEnv(temp),
        FULLMAGVALID_HUB_URL: "https://hub.invalid",
      }, encoding: "utf8", timeout: 5000,
    });
    assert.deepEqual(JSON.parse(output.trim().split("\n").at(-1)!), {
      startupScans: 1, claim: true, scans: 1,
      diff: { base_sha: "a".repeat(40), head_sha: "b".repeat(40), status: "ahead",
        ahead_by: 2, behind_by: 0, changed_files: ["testlab/README.md"] },
    });
  } finally {
    rmSync(temp, { recursive: true, force: true });
  }
});

test("canReuseBackendContainer enforces backend health, GPU availability, and commit match", async () => {
  const mod = (await import(server.href)) as {
    canReuseBackendContainer: (opts: {
      target: { running: boolean; backend_healthy: boolean; commit_sha: string };
      backendContainer: string | null;
      frontendNetwork: string | null;
      gpuAccess: string;
      checkGpu?: (c: string) => boolean;
      checkCommit?: (c: string, n: string | null, sha: string) => Promise<boolean>;
    }) => Promise<{ reusable: boolean; reason: string | null }>;
  };

  const healthyTarget = {
    running: true,
    backend_healthy: true,
    commit_sha: "02b0677fe8948a34e779397dd723da22021d971f",
  };
  const unhealthyRes = await mod.canReuseBackendContainer({
    target: { ...healthyTarget, backend_healthy: false },
    backendContainer: "fullmag-master-backend-1",
    frontendNetwork: "fullmag-master_default",
    gpuAccess: "auto",
    checkGpu: () => true,
    checkCommit: async () => true,
  });
  assert.equal(unhealthyRes.reusable, false);
  assert.match(unhealthyRes.reason ?? "", /healthy/i);

  const missingGpuRes = await mod.canReuseBackendContainer({
    target: healthyTarget,
    backendContainer: "fullmag-master-backend-1",
    frontendNetwork: "fullmag-master_default",
    gpuAccess: "required",
    checkGpu: () => false,
    checkCommit: async () => true,
  });
  assert.equal(missingGpuRes.reusable, false);
  assert.match(missingGpuRes.reason ?? "", /GPU/i);

  const staleCommitRes = await mod.canReuseBackendContainer({
    target: healthyTarget,
    backendContainer: "fullmag-master-backend-1",
    frontendNetwork: "fullmag-master_default",
    gpuAccess: "auto",
    checkGpu: () => true,
    checkCommit: async () => false,
  });
  assert.equal(staleCommitRes.reusable, false);
  assert.match(staleCommitRes.reason ?? "", /commit/i);

  const okRes = await mod.canReuseBackendContainer({
    target: healthyTarget,
    backendContainer: "fullmag-master-backend-1",
    frontendNetwork: "fullmag-master_default",
    gpuAccess: "required",
    checkGpu: () => true,
    checkCommit: async () => true,
  });
  assert.equal(okRes.reusable, true);
  assert.equal(okRes.reason, null);
});

test("provisioner executes exec_solver jobs inside backendContainer and returns output_files + rusage", () => {
  const temp = mkdtempSync(path.join(os.tmpdir(), "provisioner-exec-solver-"));
  try {
    const preload = path.join(temp, "stub-exec.mjs");
    const hub = "https://hub.invalid";
    const token = "test-fixture";
    writeFileSync(preload, `
      import childProcess from "node:child_process";
      import { EventEmitter } from "node:events";
      import { writeSync } from "node:fs";
      import { syncBuiltinESMExports } from "node:module";
      import { mock } from "node:test";
      let claimed = false;
      let stagedInput = null;
      const leases = {};
      let spawnedArgs = null;
      let launches = 0;
      const submissions = [];
      childProcess.execFileSync = (cmd, args, opts) => {
        if (cmd === "docker" && Array.isArray(args) && args[0] === "exec" && args[1] === "-i") {
          stagedInput = JSON.parse(String(opts?.input || "{}"));
          return "";
        }
        if (cmd === "docker" && Array.isArray(args) && args[0] === "exec" && args.includes("-c")) {
          return JSON.stringify({
            rusage: { cpu_time_s: 0.42, ram_peak_bytes: 12345678 },
            output_files: [
              { path: "observables.json", content_base64: Buffer.from(JSON.stringify({ kxx: -0.3333 })).toString("base64") }
            ]
          });
        }
        return "";
      };
      childProcess.spawn = (cmd, args) => {
        launches++;
        spawnedArgs = { cmd, args };
        const child = new EventEmitter();
        child.stdout = new EventEmitter();
        child.stderr = new EventEmitter();
        child.kill = () => {};
        // Observe the execution timer in the isolated child without waiting for the deadline.
        const timers = mock.method(globalThis, "setTimeout");
        setImmediate(() => {
          spawnedArgs.timeoutsMs = timers.mock.calls.map(call => call.arguments[1]);
          timers.mock.restore();
          child.stdout.emit("data", Buffer.from("container-exec-ok\\n"));
          child.emit("close", 0);
        });
        return child;
      };
      syncBuiltinESMExports();
      globalThis.fetch = async (url, init) => {
        if (url.endsWith("/api/provisioner/claim")) {
          const request = JSON.parse(init.body);
          const lane = request.lanes[0];
          leases[lane] = request.lease_ttl_s;
          if (!claimed && lane === "build_up") {
            claimed = true;
            return new Response(
              JSON.stringify({
                job: {
                  job_id: "prov_exec_1",
                  attempt_id: "att_exec_1",
                  worker_id: "runner-solver-1",
                  checkout_id: "master",
                  mode: "exec_solver",
                  backend_container: "fullmag-master-backend-1",
                  ephemeral_dir: "/tmp/testlab-ephemeral-att_exec_1",
                  exec_payload: {
                    script_rel_path: "variants/fem-gpu-robin.py",
                    files: [
                      { path: "_testlab_supervisor.py", content_base64: Buffer.from("print('ok')").toString("base64") },
                      { path: "package/variants/fem-gpu-robin.py", content_base64: Buffer.from("import fullmag").toString("base64") }
                    ],
                    env: {
                      CUDA_VISIBLE_DEVICES: "GPU-1111-2222",
                      FULLMAGVALID_DISCRETIZATION: "fem",
                      FORBIDDEN_SECRET: "must-not-pass"
                    },
                    timeout_s: 43_200
                  }
                }
              }),
              { status: 200, headers: { "content-type": "application/json" } },
            );
          }
          return new Response(JSON.stringify({ job: null }), { status: 200, headers: { "content-type": "application/json" } });
        }
        if (url.endsWith("/api/provisioner/jobs/prov_exec_1/complete")) {
          const body = JSON.parse(init.body);
          submissions.push(body);
          if (submissions.length === 1) return new Response("Bad Gateway", { status: 502 });
          writeSync(1, JSON.stringify({ submissions, launches, leases, stagedCount: stagedInput?.files?.length ?? 0, spawnedArgs, completed: body }) + "\\n");
          process.exit(0);
        }
        return new Response(JSON.stringify({ ok: true }), { status: 200, headers: { "content-type": "application/json" } });
      };
    `);
    const stdout = execFileSync(process.execPath, ["--import", preload, fileURLToPath(server)], {
      env: {
        ...isolatedProvisionerEnv(temp),
        FULLMAGVALID_HUB_URL: hub,
        FULLMAGVALID_PROVISIONER_TOKEN: token,
        FULLMAGVALID_NODE_ID: "test-node",
        FULLMAG_PROVISIONER_HEARTBEAT_MS: "5000",
        TESTLAB_PROVISIONER_POLL_MS: "50",
      },
      encoding: "utf8",
      timeout: 5000,
    });
    const parsed = JSON.parse(stdout.trim().split("\n").at(-1) || "null");
    assert.deepEqual(parsed.leases, { fast_rpc: 30, cleanup: 60, build_up: 1800 });
    assert.equal(parsed.launches, 1);
    assert.deepEqual(parsed.submissions, [parsed.completed, parsed.completed]);
    assert.equal(parsed.stagedCount, 2);
    assert.equal(parsed.spawnedArgs.cmd, "docker");
    assert.ok(parsed.spawnedArgs.timeoutsMs.includes(43_200_000), `Expected 12h execution timer, got ${parsed.spawnedArgs.timeoutsMs} ms`);
    assert.ok(parsed.spawnedArgs.args.includes("CUDA_VISIBLE_DEVICES=GPU-1111-2222"));
    assert.ok(parsed.spawnedArgs.args.includes("FULLMAGVALID_DISCRETIZATION=fem"));
    assert.ok(!parsed.spawnedArgs.args.some((a: string) => a.includes("FORBIDDEN_SECRET")));
    assert.ok(!parsed.spawnedArgs.args.some((a: string) => a.startsWith("PYTHONPATH=")), "must preserve container PYTHONPATH");
    assert.equal(parsed.completed.status, "ready");
    assert.equal(parsed.completed.result.exit_code, 0);
    assert.equal(parsed.completed.result.rusage.cpu_time_s, 0.42);
    assert.equal(parsed.completed.result.output_files.length, 1);
    assert.equal(parsed.completed.result.output_files[0].path, "observables.json");
  } finally {
    rmSync(temp, { recursive: true, force: true });
  }
});

test("solver completion stops on rejection or ambiguous acknowledgement without reporting failure", async () => {
  const { confirmSolverResult } = await import(server.href);
  const body = { claimed_by: "prov-eos", status: "ready", result: { exit_code: 0 } };
  for (const response of [
    { status: 409, data: null },
    { status: 403, data: null },
    { status: 200, data: { ok: false } },
    { status: 200, data: { ok: true, job: { job_id: "other", status: "completed" } } },
  ]) {
    const calls: unknown[] = [];
    const request = async (route: string, value: unknown) => {
      calls.push([route, value]);
      return response;
    };
    await assert.rejects(confirmSolverResult(request, "prov_1", body), { code: "SOLVER_RESULT_UNCONFIRMED" });
    assert.deepEqual(calls, [["/api/provisioner/jobs/prov_1/complete", body]]);
  }
});

test("solver completion retries a lost reply and checks the original job identity", async () => {
  const { confirmSolverResult } = await import(server.href);
  const body = { claimed_by: "prov-eos", status: "ready", result: { exit_code: 0 } };
  let calls = 0;
  await confirmSolverResult(async (route: string, value: unknown, options: { signal: AbortSignal }) => {
    assert.equal(route, "/api/provisioner/jobs/prov_1/complete");
    assert.equal(value, body);
    assert.ok(options.signal instanceof AbortSignal);
    if (++calls === 1) throw new TypeError("fetch failed");
    return { status: 200, data: { ok: true, job: { job_id: "prov_1", status: "completed" } } };
  }, "prov_1", body);
  assert.equal(calls, 2);
});

test("solver completion stops at its deadline even when a request fails slowly", async (t) => {
  const { confirmSolverResult } = await import(server.href);
  let now = 0;
  t.mock.method(performance, "now", () => now);
  let calls = 0;
  const submit = async () => {
    calls++;
    now += 1_800_000;
    return { status: 503, data: null };
  };
  await assert.rejects(confirmSolverResult(submit, "prov_1", {
    claimed_by: "prov-eos", status: "ready", result: { exit_code: 0 },
  }), { code: "SOLVER_RESULT_UNCONFIRMED" });
  assert.equal(calls, 1);
});

test("commitsHaveEquivalentSolverRuntime reuses only solver-neutral diffs and fails closed otherwise", async () => {
  const mod = (await import(server.href)) as {
    isSolverNeutralRepoPath: (p: string) => boolean;
    commitsHaveEquivalentSolverRuntime: (
      live: string,
      target: string,
      opts?: { repoPath?: string; listChangedFiles?: (a: string, b: string) => string[] },
    ) => { equivalent: boolean; exact: boolean; changedFiles: string[]; impactingFiles: string[] };
    canReuseBackendContainer: (opts: {
      target: { running: boolean; backend_healthy: boolean; commit_sha: string; path?: string };
      backendContainer: string | null;
      frontendNetwork: string | null;
      gpuAccess: string;
      checkGpu?: (c: string) => boolean;
      checkCommit?: (
        c: string,
        n: string | null,
        sha: string,
        opts?: { repoPath?: string },
      ) => Promise<boolean | { matches: boolean; exact?: boolean; liveCommit?: string | null; note?: string | null }>;
    }) => Promise<{
      reusable: boolean;
      reason: string | null;
      note?: string | null;
      liveCommit?: string | null;
      exact?: boolean;
    }>;
  };

  assert.equal(mod.isSolverNeutralRepoPath("testlab/portal/api/src/server.ts"), true);
  assert.equal(mod.isSolverNeutralRepoPath("docs/plans/roadmap.md"), true);
  assert.equal(mod.isSolverNeutralRepoPath("AGENTS.md"), true);
  assert.equal(mod.isSolverNeutralRepoPath("crates/fullmag-runner/src/lib.rs"), false);
  assert.equal(mod.isSolverNeutralRepoPath("packages/fullmag-py/src/fullmag/study.py"), false);
  assert.equal(mod.isSolverNeutralRepoPath("backends/fem/src/mfem_bridge.cpp"), false);
  assert.equal(mod.isSolverNeutralRepoPath("apps/control-room/src/app/page.tsx"), false);
  assert.equal(mod.isSolverNeutralRepoPath("Cargo.toml"), false);
  assert.equal(mod.isSolverNeutralRepoPath("Makefile"), false);
  assert.equal(mod.isSolverNeutralRepoPath("docker/all-in-one/entrypoint.py"), false);
  assert.equal(mod.isSolverNeutralRepoPath("testlab/../crates/lib.rs"), false);

  const shaA = "4cf8db237b7db8ff26bca10408ec57f0b981dc90";
  const shaB = "e9ef8e07877bb368540464046b3ac9ec998882bc";

  const exact = mod.commitsHaveEquivalentSolverRuntime(shaA, shaA);
  assert.equal(exact.equivalent, true);
  assert.equal(exact.exact, true);

  const neutral = mod.commitsHaveEquivalentSolverRuntime(shaA, shaB, {
    listChangedFiles: () => [
      "testlab/portal/api/src/server.ts",
      "docs/plans/2026-12-12-fullmagvalid.md",
      "AGENTS.md",
    ],
  });
  assert.equal(neutral.equivalent, true);
  assert.equal(neutral.exact, false);
  assert.deepEqual(neutral.impactingFiles, []);

  const solverImpact = mod.commitsHaveEquivalentSolverRuntime(shaA, shaB, {
    listChangedFiles: () => [
      "testlab/portal/api/src/server.ts",
      "packages/fullmag-py/src/fullmag/study.py",
    ],
  });
  assert.equal(solverImpact.equivalent, false);
  assert.deepEqual(solverImpact.impactingFiles, ["packages/fullmag-py/src/fullmag/study.py"]);

  const gitFailure = mod.commitsHaveEquivalentSolverRuntime(shaA, shaB, {
    listChangedFiles: () => {
      throw new Error("unknown revision");
    },
  });
  assert.equal(gitFailure.equivalent, false);

  const invalidSha = mod.commitsHaveEquivalentSolverRuntime("not-a-sha", shaB, {
    listChangedFiles: () => [],
  });
  assert.equal(invalidSha.equivalent, false);

  const reuseWithNote = await mod.canReuseBackendContainer({
    target: { running: true, backend_healthy: true, commit_sha: shaB, path: "/tmp/repo" },
    backendContainer: "fullmag-master-backend-1",
    frontendNetwork: "fullmag-master_default",
    gpuAccess: "required",
    checkGpu: () => true,
    checkCommit: async () => ({
      matches: true,
      exact: false,
      liveCommit: shaA,
      note: "binaria z 4cf8db237b7d są równoważne e9ef8e07877b",
    }),
  });
  assert.equal(reuseWithNote.reusable, true);
  assert.equal(reuseWithNote.exact, false);
  assert.equal(reuseWithNote.liveCommit, shaA);
  assert.match(reuseWithNote.note ?? "", /równoważne/);
});

test("resolveDefaultMaxSlots reserves UI headroom on multi-GPU hosts while honoring explicit override", async () => {
  const mod = (await import(server.href)) as unknown as {
    resolveDefaultMaxSlots: (opts: {
      envMaxSlots?: unknown;
      gpuCount?: number;
      hasUiRunner?: boolean;
    }) => number;
  };
  assert.equal(typeof mod.resolveDefaultMaxSlots, "function");
  assert.equal(mod.resolveDefaultMaxSlots({ gpuCount: 3, hasUiRunner: true }), 4);
  assert.equal(mod.resolveDefaultMaxSlots({ gpuCount: 3, hasUiRunner: false }), 3);
  assert.equal(mod.resolveDefaultMaxSlots({ gpuCount: 1, hasUiRunner: true }), 2);
  assert.equal(mod.resolveDefaultMaxSlots({ gpuCount: 0, hasUiRunner: true }), 2);
  assert.equal(mod.resolveDefaultMaxSlots({ gpuCount: 6, hasUiRunner: true }), 6);
  assert.equal(mod.resolveDefaultMaxSlots({ envMaxSlots: "5", gpuCount: 1, hasUiRunner: false }), 5);
  assert.equal(mod.resolveDefaultMaxSlots({ envMaxSlots: "99", gpuCount: 1, hasUiRunner: false }), 6);
  assert.equal(mod.resolveDefaultMaxSlots({ envMaxSlots: "1", gpuCount: 3, hasUiRunner: true }), 2);
});

test("runProvisioner stays alive across HTTP 502 claim errors instead of exiting with code 13", () => {
  const temp = mkdtempSync(path.join(os.tmpdir(), "provisioner-502-stay-alive-"));
  try {
    const preload = path.join(temp, "stub-502.mjs");
    const env = isolatedProvisionerEnv(temp);
    writeFileSync(preload, `
      import childProcess from "node:child_process";
      import { writeSync } from "node:fs";
      import { syncBuiltinESMExports } from "node:module";
      childProcess.execFileSync = (_cmd, args) => {
        if (Array.isArray(args) && args.includes("worktree") && args.includes("list")) {
          return "worktree " + process.env.FULLMAG_MAIN_REPO + "\\nHEAD 1111111111111111111111111111111111111111\\nbranch refs/heads/master\\n";
        }
        return "";
      };
      childProcess.execFile = (cmd, args, _opts, done) => {
        setImmediate(() => done(null, childProcess.execFileSync(cmd, args), ""));
      };
      syncBuiltinESMExports();
      let claimAttempts = 0;
      globalThis.fetch = async (url) => {
        if (String(url).endsWith("/api/provisioner/claim")) {
          claimAttempts += 1;
          if (claimAttempts >= 6) {
            writeSync(1, JSON.stringify({ stayedAlive: true, claimAttempts }) + "\\n");
            process.exit(0);
          }
          return new Response("Bad Gateway", { status: 502 });
        }
        return new Response("Bad Gateway", { status: 502 });
      };
    `);
    const stdout = execFileSync(process.execPath, ["--import", preload, fileURLToPath(server)], {
      env: {
        ...env,
        FULLMAGVALID_HUB_URL: "https://hub.invalid",
        FULLMAGVALID_PROVISIONER_TOKEN: "test-fixture",
        FULLMAGVALID_NODE_ID: "test-node",
        FULLMAG_PROVISIONER_POLL_MS: "40",
        FULLMAG_PROVISIONER_HEARTBEAT_MS: "60000",
      },
      encoding: "utf8",
      timeout: 5000,
    });
    const lastLine = stdout.trim().split("\n").at(-1) || "null";
    const parsed = JSON.parse(lastLine);
    assert.equal(parsed?.stayedAlive, true);
    assert.ok((parsed?.claimAttempts ?? 0) >= 6);
  } finally {
    rmSync(temp, { recursive: true, force: true });
  }
});

test("resolveRepoSuiteDockerSpec resolves auto:fullmag-dev-backend with cleared entrypoint and env flags", async () => {
  const mod = (await import(server.href)) as unknown as {
    resolveRepoSuiteDockerSpec: (opts: {
      image: string;
      cmd: string[];
      env?: Record<string, string> | null;
      workspacePath: string;
      containerLabel: string;
      execCommand?: (cmd: string, args: string[]) => Promise<{ exitCode: number; stdout: string; stderr: string }>;
    }) => Promise<{ resolvedImage: string; dockerArgs: string[] }>;
  };

  assert.equal(typeof mod.resolveRepoSuiteDockerSpec, "function");

  const resolved = await mod.resolveRepoSuiteDockerSpec({
    image: "auto:fullmag-dev-backend",
    cmd: ["python3", "-B", "-m", "unittest", "discover", "-s", "packages/fullmag-py/tests", "-p", "test_api.py", "-v"],
    env: { PYTHONPATH: "/workspace/packages/fullmag-py/src", PYTHONDONTWRITEBYTECODE: "1" },
    workspacePath: "/repo/fullmag",
    containerLabel: "fmv-suite-test",
    execCommand: async () => ({
      exitCode: 0,
      stdout: "fullmag/development-backend:inputs-abc12345\t2026-12-21 10:00:00 +0000 UTC\n",
      stderr: "",
    }),
  });

  assert.equal(resolved.resolvedImage, "fullmag/development-backend:inputs-abc12345");
  assert.ok(resolved.dockerArgs.includes("--network"));
  assert.ok(resolved.dockerArgs.includes("none"));
  assert.ok(resolved.dockerArgs.includes("--entrypoint"));
  assert.ok(resolved.dockerArgs.includes("PYTHONPATH=/workspace/packages/fullmag-py/src"));
  assert.ok(resolved.dockerArgs.includes("PYTHONDONTWRITEBYTECODE=1"));
  assert.ok(resolved.dockerArgs.includes("/repo/fullmag:/workspace:ro"));
  const imgIdx = resolved.dockerArgs.indexOf("fullmag/development-backend:inputs-abc12345");
  assert.ok(imgIdx > resolved.dockerArgs.indexOf("--entrypoint"));
  assert.equal(resolved.dockerArgs[imgIdx + 1], "python3");

  // Fails closed when no local fullmag/development-backend image is available
  await assert.rejects(
    () =>
      mod.resolveRepoSuiteDockerSpec({
        image: "auto:fullmag-dev-backend",
        cmd: ["python3", "--version"],
        workspacePath: "/repo/fullmag",
        containerLabel: "fmv-suite-missing",
        execCommand: async () => ({ exitCode: 0, stdout: "", stderr: "" }),
      }),
    /Brak lokalnego obrazu fullmag\/development-backend/,
  );

  // Rejects invalid environment variable names
  await assert.rejects(
    () =>
      mod.resolveRepoSuiteDockerSpec({
        image: "python:3.12-slim",
        cmd: ["python3", "--version"],
        env: { "bad-name": "1" },
        workspacePath: "/repo/fullmag",
        containerLabel: "fmv-suite-badenv",
      }),
    /Nieprawidłowa nazwa zmiennej środowiskowej/,
  );
});

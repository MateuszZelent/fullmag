import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const server = new URL("../../../adapters/fullmag-provisioner/server.mjs", import.meta.url);
const wrapper = new URL("../../../deploy/remote-runner/start-provisioner.mjs", import.meta.url);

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
      PATH: "",
      FMV_RUNNER_ENV_FILE: envFile,
      FMV_PROVISIONER_ENV_FILE: path.join(temp, "absent.env"),
      FULLMAG_MAIN_REPO: path.join(temp, "absent-repo"),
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
          return "worktree " + ${JSON.stringify(temp)} + "\\nHEAD 1111111111111111111111111111111111111111\\nbranch refs/heads/master\\n";
        }
        return "";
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
        PATH: "",
        FULLMAGVALID_HUB_URL: hub,
        FULLMAGVALID_PROVISIONER_TOKEN: token,
        FULLMAG_MAIN_REPO: temp,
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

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

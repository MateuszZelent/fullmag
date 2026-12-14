import assert from "node:assert/strict";
import { execFile, execFileSync } from "node:child_process";
import { createHash, randomBytes } from "node:crypto";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import http from "node:http";
import { tmpdir } from "node:os";
import path from "node:path";
import type { Duplex } from "node:stream";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { promisify } from "node:util";

const execFileAsync = promisify(execFile);

import YAML from "yaml";

import {
  createAuthenticatedHubClient,
  pullScenarioPackage,
} from "../dist/auth-client.js";
import {
  publishScenarioDirectory,
  validateScenarioDirectory,
} from "../dist/index.js";
import { startModeALoopbackMultiplexer } from "../dist/mode-a-multiplexer.js";
import {
  buildModeARecorderShellHtml,
  compileUiScenarioDirectory,
  runModeAUiRecorder,
} from "../dist/ui-record.js";

const RFC6455_GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
const __dirname = path.dirname(fileURLToPath(import.meta.url));
const CLI_BIN_PATH = path.resolve(__dirname, "../dist/cli.js");

function encodeClientTextWsFrame(text: string): Buffer {
  const payload = Buffer.from(text, "utf8");
  const mask = randomBytes(4);
  const headerLen = payload.length < 126 ? 2 : 4;
  const frame = Buffer.alloc(headerLen + 4 + payload.length);
  frame[0] = 0x81; // FIN + text frame
  if (payload.length < 126) {
    frame[1] = 0x80 | payload.length;
    mask.copy(frame, 2);
    for (let i = 0; i < payload.length; i += 1) {
      frame[6 + i] = payload[i]! ^ mask[i % 4]!;
    }
  } else {
    frame[1] = 0x80 | 126;
    frame.writeUInt16BE(payload.length, 2);
    mask.copy(frame, 4);
    for (let i = 0; i < payload.length; i += 1) {
      frame[8 + i] = payload[i]! ^ mask[i % 4]!;
    }
  }
  return frame;
}

function encodeServerTextWsFrame(text: string): Buffer {
  const payload = Buffer.from(text, "utf8");
  const headerLen = payload.length < 126 ? 2 : 4;
  const frame = Buffer.alloc(headerLen + payload.length);
  frame[0] = 0x81;
  if (payload.length < 126) {
    frame[1] = payload.length;
    payload.copy(frame, 2);
  } else {
    frame[1] = 126;
    frame.writeUInt16BE(payload.length, 2);
    payload.copy(frame, 4);
  }
  return frame;
}

function decodeWsTextFrame(buf: Buffer): string | null {
  if (buf.length < 2) return null;
  const masked = (buf[1]! & 0x80) !== 0;
  let len = buf[1]! & 0x7f;
  let offset = 2;
  if (len === 126) {
    if (buf.length < 4) return null;
    len = buf.readUInt16BE(2);
    offset = 4;
  }
  let mask: Buffer | null = null;
  if (masked) {
    if (buf.length < offset + 4) return null;
    mask = buf.subarray(offset, offset + 4);
    offset += 4;
  }
  if (buf.length < offset + len) return null;
  const payload = Buffer.from(buf.subarray(offset, offset + len));
  if (mask) {
    for (let i = 0; i < payload.length; i += 1) {
      payload[i] = payload[i]! ^ mask[i % 4]!;
    }
  }
  return payload.toString("utf8");
}

test("HubApiClient sends Authorization Bearer fmv_ token and pullScenarioPackage writes real package files", async () => {
  let seenAuth = "";
  const srv = http.createServer((req, res) => {
    seenAuth = req.headers.authorization ?? "";
    if (req.url === "/api/scenarios/cr-smoke") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify({ scenario_id: "cr-smoke", latest_version_id: "ver_9" }));
      return;
    }
    if (req.url === "/api/versions/ver_9/files") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(
        JSON.stringify({
          files: {
            "scenario.yaml":
              "schema_version: testlab/v1\nid: cr-smoke\nname: Smoke\nmode: ui\nui_scope: interface_only\n",
            "scenario.spec.ts":
              "import { test } from '@playwright/test';\ntest('real code', async () => {});\n",
          },
        }),
      );
      return;
    }
    res.writeHead(404).end();
  });
  await new Promise<void>((r) => srv.listen(0, "127.0.0.1", r));
  const hubUrl = `http://127.0.0.1:${(srv.address() as { port: number }).port}`;
  const outDir = mkdtempSync(path.join(tmpdir(), "fmv-pull-"));
  try {
    const client = createAuthenticatedHubClient({ hubUrl, token: "fmv_test_secret_123" });
    await pullScenarioPackage(client, "cr-smoke", outDir);
    assert.equal(seenAuth, "Bearer fmv_test_secret_123");
    assert.ok(readFileSync(path.join(outDir, "scenario.spec.ts"), "utf8").includes("real code"));

    // Verify FMV_TOKEN env fallback when options.token is omitted
    const prevEnvToken = process.env.FMV_TOKEN;
    process.env.FMV_TOKEN = "fmv_env_fallback_456";
    try {
      const envClient = createAuthenticatedHubClient({ hubUrl });
      await envClient.getJson("/api/scenarios/cr-smoke");
      assert.equal(seenAuth, "Bearer fmv_env_fallback_456");

      // Also exercise `testlab pull <id> --hub <url> --out <dir>` CLI command end-to-end (async so parent HTTP server responds!)
      const cliOutDir = path.join(outDir, "cli-pulled");
      await execFileAsync(
        process.execPath,
        [CLI_BIN_PATH, "pull", "cr-smoke", "--hub", hubUrl, "--out", cliOutDir],
        { encoding: "utf8" },
      );
      assert.equal(seenAuth, "Bearer fmv_env_fallback_456");
      assert.ok(
        readFileSync(path.join(cliOutDir, "scenario.spec.ts"), "utf8").includes("real code"),
      );
    } finally {
      if (prevEnvToken === undefined) {
        delete process.env.FMV_TOKEN;
      } else {
        process.env.FMV_TOKEN = prevEnvToken;
      }
    }
  } finally {
    rmSync(outDir, { recursive: true, force: true });
    srv.close();
  }
});

test("pullScenarioPackage supports live Hub files[] listing, decodes base64: .fms archives (P3-R5), and rejects path traversal fail-closed", async () => {
  const rawFmsBinary = Buffer.from([0x50, 0x4b, 0x03, 0x04, 0xde, 0xad, 0xbe, 0xef, 0x00, 0xff]);
  const fmsPrefixed = `base64:${rawFmsBinary.toString("base64")}`;
  let maliciousMode = false;

  const srv = http.createServer((req, res) => {
    if (req.url === "/api/scenarios/fms-study") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(
        JSON.stringify({
          scenario: {
            scenario_id: "fms-study",
            latest_version_id: maliciousMode ? "ver_evil" : "fms-study@v2",
          },
        }),
      );
      return;
    }
    if (req.url === "/api/versions/fms-study%40v2/files") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(
        JSON.stringify({
          version_id: "fms-study@v2",
          files: ["scenario.yaml", "scenario.spec.ts", "fixtures/auto_seed.fms"],
        }),
      );
      return;
    }
    if (req.url === "/api/versions/fms-study%40v2/files/scenario.yaml") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(
        JSON.stringify({
          file: {
            relative_path: "scenario.yaml",
            content: "schema_version: testlab/v1\nscenario_id: fms-study\n",
            sha256: "0".repeat(64),
          },
        }),
      );
      return;
    }
    if (req.url === "/api/versions/fms-study%40v2/files/scenario.spec.ts") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(
        JSON.stringify({
          file: {
            relative_path: "scenario.spec.ts",
            content: "// preserved authored typescript spec\n",
            sha256: "1".repeat(64),
          },
        }),
      );
      return;
    }
    if (req.url === "/api/versions/fms-study%40v2/files/fixtures/auto_seed.fms") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(
        JSON.stringify({
          file: {
            relative_path: "fixtures/auto_seed.fms",
            content: fmsPrefixed,
            sha256: "2".repeat(64),
          },
        }),
      );
      return;
    }
    if (req.url === "/api/versions/ver_evil/files") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(
        JSON.stringify({
          files: {
            "scenario.yaml": "ok: true\n",
            "../escaped-outside.txt": "pwned",
          },
        }),
      );
      return;
    }
    res.writeHead(404).end();
  });

  await new Promise<void>((r) => srv.listen(0, "127.0.0.1", r));
  const hubUrl = `http://127.0.0.1:${(srv.address() as { port: number }).port}`;
  const root = mkdtempSync(path.join(tmpdir(), "fmv-pull-p3r5-"));
  try {
    const outDir = path.join(root, "good");
    const client = createAuthenticatedHubClient({ hubUrl, token: "fmv_tok_live" });
    await pullScenarioPackage(client, "fms-study", outDir);

    assert.equal(
      readFileSync(path.join(outDir, "scenario.spec.ts"), "utf8"),
      "// preserved authored typescript spec\n",
    );
    const diskFmsBytes = readFileSync(path.join(outDir, "fixtures", "auto_seed.fms"));
    assert.equal(Buffer.compare(diskFmsBytes, rawFmsBinary), 0);

    // Path traversal must fail closed before writing ANY files into evilDir
    maliciousMode = true;
    const evilDir = path.join(root, "evil");
    await assert.rejects(
      () => pullScenarioPackage(client, "fms-study", evilDir),
      /traversal|unsafe|path/i,
    );
    assert.equal(existsSync(path.join(root, "escaped-outside.txt")), false);
    assert.equal(existsSync(path.join(evilDir, "scenario.yaml")), false);
  } finally {
    rmSync(root, { recursive: true, force: true });
    srv.close();
  }
});

test("startModeALoopbackMultiplexer serves /__fmv_recorder__ and proxies /workspace from identical origin", async () => {
  const upstream = http.createServer((req, res) => {
    res.writeHead(200, {
      "content-type": "text/html",
      "content-security-policy": "default-src 'self'; frame-ancestors 'self'",
    });
    res.end(`<html><body>ControlRoom:${req.url}</body></html>`);
  });
  await new Promise<void>((r) => upstream.listen(0, "127.0.0.1", r));
  const targetOrigin = `http://127.0.0.1:${(upstream.address() as { port: number }).port}`;
  const mux = await startModeALoopbackMultiplexer({
    targetOrigin,
    recorderHtml: "<html><body><iframe id='fmv-target-frame' src='/workspace'></iframe></body></html>",
  });
  try {
    const shellRes = await fetch(`${mux.origin}/__fmv_recorder__`);
    const proxiedRes = await fetch(`${mux.origin}/workspace`);
    assert.equal(shellRes.status, 200);
    assert.equal(proxiedRes.status, 200);
    assert.ok((await proxiedRes.text()).includes("ControlRoom:/workspace"));
    assert.equal(
      proxiedRes.headers.get("content-security-policy"),
      "default-src 'self'; frame-ancestors 'self'",
    );
  } finally {
    await mux.close();
    upstream.close();
  }
});

test("startModeALoopbackMultiplexer tunnels bidirectional WebSocket upgrades to targetOrigin", async () => {
  const upstreamSockets = new Set<Duplex>();
  const upstream = http.createServer((_req, res) => {
    res.writeHead(200).end("ok");
  });
  upstream.on("upgrade", (req, socket, _head) => {
    upstreamSockets.add(socket);
    socket.on("close", () => upstreamSockets.delete(socket));
    if (req.url !== "/v2/sessions/current/events/ws") {
      socket.write("HTTP/1.1 404 Not Found\r\n\r\n");
      socket.destroy();
      return;
    }
    const key = req.headers["sec-websocket-key"];
    const accept = createHash("sha1")
      .update(`${String(key)}${RFC6455_GUID}`)
      .digest("base64");
    socket.write(
      [
        "HTTP/1.1 101 Switching Protocols",
        "Upgrade: websocket",
        "Connection: Upgrade",
        `Sec-WebSocket-Accept: ${accept}`,
        "",
        "",
      ].join("\r\n"),
    );
    socket.on("data", (chunk: Buffer) => {
      const msg = decodeWsTextFrame(chunk);
      if (msg !== null) {
        socket.write(encodeServerTextWsFrame(`ack:${msg}`));
      }
    });
  });

  await new Promise<void>((r) => upstream.listen(0, "127.0.0.1", r));
  const targetOrigin = `http://127.0.0.1:${(upstream.address() as { port: number }).port}`;
  const mux = await startModeALoopbackMultiplexer({
    targetOrigin,
    recorderHtml: "<html><body>mux</body></html>",
  });

  try {
    const muxUrl = new URL(`${mux.origin}/v2/sessions/current/events/ws`);
    const wsKey = randomBytes(16).toString("base64");
    const echoed = await new Promise<string>((resolve, reject) => {
      const req = http.request({
        hostname: muxUrl.hostname,
        port: Number(muxUrl.port),
        path: muxUrl.pathname,
        method: "GET",
        headers: {
          Connection: "Upgrade",
          Upgrade: "websocket",
          "Sec-WebSocket-Version": "13",
          "Sec-WebSocket-Key": wsKey,
        },
      });
      req.on("error", reject);
      req.on("upgrade", (_res, socket, head) => {
        const chunks: Buffer[] = head.length > 0 ? [head] : [];
        socket.on("data", (chunk: Buffer) => {
          chunks.push(chunk);
          const decoded = decodeWsTextFrame(Buffer.concat(chunks));
          if (decoded !== null) {
            socket.destroy();
            resolve(decoded);
          }
        });
        socket.write(encodeClientTextWsFrame("scene_revision:42"));
      });
      req.end();
    });

    assert.equal(echoed, "ack:scene_revision:42");
  } finally {
    await mux.close();
    for (const s of upstreamSockets) s.destroy();
    upstream.close();
  }
});

test("validateScenarioDirectory and publishScenarioDirectory support full v4 multi-file packages, steps:[] ui_stages synthesis, and binary .fms Base64 upload", async () => {
  const root = mkdtempSync(path.join(tmpdir(), "fmv-v4-val-pub-"));
  const seenRequests: Array<{ method: string; url: string; auth: string; body: unknown }> = [];
  const hub = http.createServer(async (req, res) => {
    const chunks: Buffer[] = [];
    for await (const c of req) chunks.push(c as Buffer);
    const rawText = Buffer.concat(chunks).toString("utf8");
    seenRequests.push({
      method: req.method ?? "GET",
      url: req.url ?? "",
      auth: req.headers.authorization ?? "",
      body: rawText ? JSON.parse(rawText) : null,
    });

    if (req.method === "GET" && req.url?.startsWith("/api/scenarios/")) {
      res.writeHead(404, { "content-type": "application/json" });
      res.end(JSON.stringify({ error: "Not found" }));
      return;
    }
    if (req.method === "POST" && req.url === "/api/scenarios") {
      const parsed = JSON.parse(rawText) as { scenario_id: string };
      res.writeHead(201, { "content-type": "application/json" });
      res.end(
        JSON.stringify({
          scenario: {
            scenario_id: parsed.scenario_id,
            latest_version_id: `${parsed.scenario_id}@v1`,
            latest_version: {
              version_id: `${parsed.scenario_id}@v1`,
              qualification_status: "pending_verification",
              package_sha256: "a".repeat(64),
            },
          },
          version: {
            version_id: `${parsed.scenario_id}@v1`,
            qualification_status: "pending_verification",
            package_sha256: "a".repeat(64),
          },
          card_url: `/?scenario=${parsed.scenario_id}&version=${parsed.scenario_id}%40v1`,
        }),
      );
      return;
    }
    res.writeHead(404).end();
  });

  await new Promise<void>((r) => hub.listen(0, "127.0.0.1", r));
  const hubUrl = `http://127.0.0.1:${(hub.address() as { port: number }).port}`;

  try {
    // 1. Solver v4 package with reference.mx3, observables.py, variants/*.py, and field3d.close
    const solverDir = path.join(root, "cube-v4-study");
    mkdirSync(path.join(solverDir, "variants"), { recursive: true });
    writeFileSync(
      path.join(solverDir, "scenario.yaml"),
      `schema_version: testlab/v1
scenario_id: cube-v4-study
title: Cube 4-lane v4 study
goal: Verify field3d.close and multi-file package upload.
mode: solver_headless
entrypoint: scenario.py
target: fullmag-solver
profile: fullmag-solver-gpu
timeout_s: 300
inputs: []
assertions:
  - assertion_id: a_field
    kind: field3d.close
    quantity: m
    baseline_source: oracle_mumax3
    invariance: none
    max_rel_l2_interior: 0.01
`,
      "utf8",
    );
    writeFileSync(path.join(solverDir, "scenario.py"), "print('base variant')\n", "utf8");
    writeFileSync(path.join(solverDir, "reference.mx3"), "SetGridSize(32, 32, 32)\nRelax()\n", "utf8");
    writeFileSync(path.join(solverDir, "observables.py"), "def compute():\n    return {'ok': 1}\n", "utf8");
    writeFileSync(path.join(solverDir, "variants", "fem_gpu.py"), "print('fem_gpu variant')\n", "utf8");

    const solverVal = validateScenarioDirectory(solverDir);
    assert.equal(solverVal.ok, true, JSON.stringify(solverVal.errors));
    assert.ok(solverVal.package_files?.["reference.mx3"]?.includes("SetGridSize"));
    assert.ok(solverVal.package_files?.["observables.py"]?.includes("def compute"));
    assert.ok(solverVal.package_files?.["variants/fem_gpu.py"]?.includes("fem_gpu variant"));

    await publishScenarioDirectory(solverDir, {
      portalUrl: hubUrl,
      token: "fmv_publish_tok_777",
    });

    // 2. UI v4 package with steps: [], assertions: [], binary .fms seed, ui_stages[], and compiled spec
    const uiDir = path.join(root, "cr-stage-fms");
    mkdirSync(path.join(uiDir, "fixtures"), { recursive: true });
    const rawFms = Buffer.from([0x89, 0x46, 0x4d, 0x53, 0x01, 0x02, 0x03, 0x04]);
    writeFileSync(path.join(uiDir, "fixtures", "auto_seed.fms"), rawFms);
    writeFileSync(
      path.join(uiDir, "fixtures", "auto_seed.workspace.json"),
      '{"layout":{"preset":"default"}}\n',
      "utf8",
    );
    writeFileSync(
      path.join(uiDir, "scenario.yaml"),
      `schema_version: testlab/v1
scenario_id: cr-stage-fms
title: Control Room Stage Recorder FMS
goal: Validate steps:[] synthesis with ui_stages and binary .fms Base64 encoding.
mode: ui
ui_scope: interface_only
entrypoint: scenario.spec.ts
target: fullmag-control-room
profile: fullmag-chromium
timeout_s: 120
webgl_profile: swiftshader
ui_seed:
  kind: fms_archive
  archive_path: fixtures/auto_seed.fms
  restore_mode: resume
  workspace_state_path: fixtures/auto_seed.workspace.json
ui_guardian_policy:
  quick_on_every_stage: true
  check_reduced_transparency: true
  fail_on_warning: false
inputs: []
steps: []
assertions: []
ui_stages:
  - stage_id: stage_1
    title: Open command search
    setup_actions: []
    seal_action:
      kind: click
      target:
        strategy: aria_role
        role: button
        name: Command search
    barriers: []
    assertions:
      - kind: dom_visible
        target:
          strategy: aria_role
          role: dialog
        expected: true
    guardian_checkpoint: quick
`,
      "utf8",
    );

    const compiledRes = compileUiScenarioDirectory(uiDir);
    assert.equal(compiledRes.ok, true);
    assert.ok(existsSync(path.join(uiDir, "scenario.spec.ts")));

    const uiVal = validateScenarioDirectory(uiDir);
    assert.equal(uiVal.ok, true, JSON.stringify(uiVal.errors));
    assert.deepEqual(uiVal.manifest?.steps, [
      { step_id: "stage_1", action: "Open command search" },
    ]);
    assert.equal(
      uiVal.package_files?.["fixtures/auto_seed.fms"],
      `base64:${rawFms.toString("base64")}`,
    );

    await publishScenarioDirectory(uiDir, {
      portalUrl: hubUrl,
      token: "fmv_publish_tok_777",
    });

    const postReqs = seenRequests.filter((r) => r.method === "POST" && r.url === "/api/scenarios");
    assert.equal(postReqs.length, 2);
    assert.equal(postReqs[0]!.auth, "Bearer fmv_publish_tok_777");
    const solverBody = postReqs[0]!.body as { package_files: Record<string, string> };
    assert.ok(solverBody.package_files["reference.mx3"]?.includes("Relax()"));
    assert.ok(solverBody.package_files["observables.py"]?.includes("def compute()"));
    assert.ok(solverBody.package_files["variants/fem_gpu.py"]?.includes("fem_gpu variant"));

    const uiBody = postReqs[1]!.body as {
      package_files: Record<string, string>;
      ui_stages: unknown[];
      ui_seed: { kind: string };
    };
    assert.equal(
      uiBody.package_files["fixtures/auto_seed.fms"],
      `base64:${rawFms.toString("base64")}`,
    );
    assert.equal(uiBody.ui_seed.kind, "fms_archive");
    assert.equal(uiBody.ui_stages.length, 1);
  } finally {
    rmSync(root, { recursive: true, force: true });
    hub.close();
  }
});

test("testlab ui compile preserves @testlab-custom blocks and enforces --allow-drop-custom-blocks fail-closed", () => {
  const root = mkdtempSync(path.join(tmpdir(), "fmv-ui-compile-"));
  try {
    const pkgDir = path.join(root, "compile-demo");
    mkdirSync(pkgDir, { recursive: true });
    const twoStageYaml = `schema_version: testlab/v1
scenario_id: compile-demo
title: Compile Custom Blocks Demo
goal: Test custom block preservation and orphan guard in testlab ui compile.
mode: ui
ui_scope: interface_only
entrypoint: scenario.spec.ts
inputs: []
steps: []
assertions: []
ui_stages:
  - stage_id: stage_1
    title: Click first button
    setup_actions: []
    seal_action:
      kind: click
      target:
        strategy: scoped_testid
        testid: btn-first
    barriers: []
    assertions: []
    guardian_checkpoint: none
  - stage_id: stage_2
    title: Click second button
    setup_actions: []
    seal_action:
      kind: click
      target:
        strategy: scoped_testid
        testid: btn-second
    barriers: []
    assertions: []
    guardian_checkpoint: none
`;
    writeFileSync(path.join(pkgDir, "scenario.yaml"), twoStageYaml, "utf8");

    execFileSync(process.execPath, [CLI_BIN_PATH, "ui", "compile", pkgDir], {
      encoding: "utf8",
    });

    const specPath = path.join(pkgDir, "scenario.spec.ts");
    const initialSpec = readFileSync(specPath, "utf8");
    const withCustomStage2 = initialSpec.replace(
      "    // @testlab-custom-start:stage_2\n    // @testlab-custom-end:stage_2",
      "    // @testlab-custom-start:stage_2\n    await expect(page).toHaveURL(/workspace/);\n    // @testlab-custom-end:stage_2",
    );
    writeFileSync(specPath, withCustomStage2, "utf8");

    // Recompile with stage_2 still present -> custom block must be preserved
    const recompiled = compileUiScenarioDirectory(pkgDir);
    assert.deepEqual(recompiled.preserved_block_ids, ["stage_2"]);
    assert.ok(readFileSync(specPath, "utf8").includes("toHaveURL(/workspace/)"));

    // Remove stage_2 from scenario.yaml -> must fail closed without --allow-drop-custom-blocks
    const oneStageYaml = twoStageYaml.split("  - stage_id: stage_2")[0]!;
    writeFileSync(path.join(pkgDir, "scenario.yaml"), oneStageYaml, "utf8");

    assert.throws(
      () =>
        execFileSync(process.execPath, [CLI_BIN_PATH, "ui", "compile", pkgDir], {
          encoding: "utf8",
          stdio: "pipe",
        }),
      /CUSTOM_BLOCK_ORPHANED:stage_2/,
    );

    // Passing --allow-drop-custom-blocks allows dropping the orphaned block cleanly
    execFileSync(
      process.execPath,
      [CLI_BIN_PATH, "ui", "compile", pkgDir, "--allow-drop-custom-blocks"],
      { encoding: "utf8" },
    );
    assert.equal(readFileSync(specPath, "utf8").includes("toHaveURL(/workspace/)"), false);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("Mode A ui-record 1760x900 shell, loopback multiplexer, and FullmagRecorderSessionHost persist offline-dir and sync Hub drafts", async () => {
  const shellHtml = buildModeARecorderShellHtml({ scenarioId: "mode-a-demo" });
  assert.ok(shellHtml.includes('id="fmv-target-frame"'));
  assert.ok(shellHtml.includes('src="/workspace"'));
  assert.ok(shellHtml.includes('width="1440"'));
  assert.ok(shellHtml.includes('height="900"'));
  assert.ok(shellHtml.includes('data-testid="stage-recorder-rail"'));
  assert.ok(shellHtml.includes("320px"));

  // Upstream fake Control Room + OpenAPI v2 endpoints
  const upstream = http.createServer((req, res) => {
    if (req.url === "/workspace") {
      res.writeHead(200, {
        "content-type": "text/html",
        "content-security-policy": "default-src 'self'; frame-ancestors 'self'",
      });
      res.end("<html><body><main>Control Room</main></body></html>");
      return;
    }
    if (req.url === "/v2/sessions/current") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify({ session_id: "sess_1", name: "demo" }));
      return;
    }
    if (req.url === "/v2/sessions/current/status") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(
        JSON.stringify({
          session: {
            session_id: "sess_1",
            session_epoch: 1,
            request_scope_epoch: "local:1",
          },
        }),
      );
      return;
    }
    if (req.url === "/v2/sessions/current/meshing/builds/latest-successful") {
      res.writeHead(404).end();
      return;
    }
    if (
      req.url === "/v2/sessions/current/simulation/runs/current" ||
      req.url === "/v2/sessions/current/simulation/stages/results"
    ) {
      res.writeHead(404).end();
      return;
    }
    if (req.url === "/v2/sessions/current/model/script") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify({ source: "import fullmag as fm\n# seeded script\n", script_revision: 1 }));
      return;
    }
    if (req.url?.startsWith("/v2/sessions/current/workspace/") || req.url?.startsWith("/v2/sessions/current/visualization/")) {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify({ ok: true }));
      return;
    }
    res.writeHead(404).end();
  });

  const hubCalls: Array<{ method: string; url: string; auth: string; body: unknown }> = [];
  const hub = http.createServer(async (req, res) => {
    const chunks: Buffer[] = [];
    for await (const c of req) chunks.push(c as Buffer);
    const raw = Buffer.concat(chunks).toString("utf8");
    hubCalls.push({
      method: req.method ?? "GET",
      url: req.url ?? "",
      auth: req.headers.authorization ?? "",
      body: raw ? JSON.parse(raw) : null,
    });
    if (req.method === "POST" && req.url === "/api/ui-recorder/sessions") {
      res.writeHead(201, { "content-type": "application/json" });
      res.end(
        JSON.stringify({
          session: {
            recorder_session_id: "rec_mode_a_1",
            scenario_id: "mode-a-demo",
            mode: "local_headed",
            status: "dirty_prep",
          },
        }),
      );
      return;
    }
    if (req.method === "PATCH" && req.url === "/api/ui-recorder/sessions/rec_mode_a_1") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify({ session: { recorder_session_id: "rec_mode_a_1", status: "recording" } }));
      return;
    }
    if (req.method === "POST" && req.url === "/api/ui-recorder/sessions/rec_mode_a_1/save-version") {
      res.writeHead(201, { "content-type": "application/json" });
      res.end(
        JSON.stringify({
          version: { version_id: "mode-a-demo@v2", package_sha256: "b".repeat(64) },
        }),
      );
      return;
    }
    res.writeHead(404).end();
  });

  await Promise.all([
    new Promise<void>((r) => upstream.listen(0, "127.0.0.1", r)),
    new Promise<void>((r) => hub.listen(0, "127.0.0.1", r)),
  ]);
  const targetUrl = `http://127.0.0.1:${(upstream.address() as { port: number }).port}`;
  const hubUrl = `http://127.0.0.1:${(hub.address() as { port: number }).port}`;
  const root = mkdtempSync(path.join(tmpdir(), "fmv-mode-a-rec-"));
  const offlineDir = path.join(root, "mode-a-demo");

  try {
    const recResult = await runModeAUiRecorder({
      scenarioId: "mode-a-demo",
      targetUrl,
      offlineDir,
      hubUrl,
      token: "fmv_mode_a_secret",
      browserDriver: async ({ muxOrigin, host }) => {
        // Verify shell & same-origin proxied Control Room under CSP frame-ancestors 'self'
        const shellRes = await fetch(`${muxOrigin}/__fmv_recorder__`);
        assert.equal(shellRes.status, 200);
        const wsRes = await fetch(`${muxOrigin}/workspace`);
        assert.equal(wsRes.status, 200);
        assert.equal(
          wsRes.headers.get("content-security-policy"),
          "default-src 'self'; frame-ancestors 'self'",
        );

        // Simulate first Ctrl+Click seal via FullmagRecorderSessionHost
        await host.handleCapturedSealPointerDown({
          clientX: 420,
          clientY: 180,
          sealModifier: "ctrl",
          inspectorDirtyDraftActions: [],
          target: {
            strategy: "aria_role",
            role: "button",
            name: "Command search",
          },
        });

        // Exercise Mode A recorder shell API endpoints (/state, /command, /save, /finish)
        const stateRes = await fetch(`${muxOrigin}/__fmv_recorder__/api/state`);
        assert.equal(stateRes.status, 200);
        const stateJson = (await stateRes.json()) as { snapshot: { stages: Array<{ stage_id: string }> } };
        assert.equal(stateJson.snapshot.stages.length, 1);

        const renameRes = await fetch(`${muxOrigin}/__fmv_recorder__/api/command`, {
          method: "POST",
          headers: { "content-type": "application/json" },
          body: JSON.stringify({
            command: {
              type: "rename_stage",
              stageId: "stage_1",
              title: "Otwórz wyszukiwarkę poleceń",
            },
          }),
        });
        assert.equal(renameRes.status, 200);

        const finishRes = await fetch(`${muxOrigin}/__fmv_recorder__/api/finish`, {
          method: "POST",
        });
        assert.equal(finishRes.status, 200);
      },
    });

    assert.equal(recResult.stages_count, 1);
    assert.ok(existsSync(path.join(offlineDir, "scenario.yaml")));
    assert.ok(existsSync(path.join(offlineDir, "scenario.spec.ts")));
    assert.ok(
      readFileSync(path.join(offlineDir, "fixtures", "auto_seed.py"), "utf8").includes(
        "seeded script",
      ),
    );
    const parsedManifest = YAML.parse(
      readFileSync(path.join(offlineDir, "scenario.yaml"), "utf8"),
    ) as { ui_stages: Array<{ title: string }>; ui_seed: { kind: string } };
    assert.equal(parsedManifest.ui_seed.kind, "python_script");
    assert.equal(parsedManifest.ui_stages[0]?.title, "Otwórz wyszukiwarkę poleceń");

    // Recorded directory must pass full validateScenarioDirectory
    const validated = validateScenarioDirectory(offlineDir);
    assert.equal(validated.ok, true, JSON.stringify(validated.errors));

    // Hub received Bearer-authenticated POST session, PATCH draft, and POST save-version
    assert.ok(
      hubCalls.some(
        (c) =>
          c.method === "POST" &&
          c.url === "/api/ui-recorder/sessions" &&
          c.auth === "Bearer fmv_mode_a_secret",
      ),
    );
    assert.ok(
      hubCalls.some(
        (c) =>
          c.method === "PATCH" &&
          c.url === "/api/ui-recorder/sessions/rec_mode_a_1" &&
          c.auth === "Bearer fmv_mode_a_secret",
      ),
    );
    assert.ok(
      hubCalls.some(
        (c) =>
          c.method === "POST" &&
          c.url === "/api/ui-recorder/sessions/rec_mode_a_1/save-version" &&
          c.auth === "Bearer fmv_mode_a_secret",
      ),
    );
  } finally {
    rmSync(root, { recursive: true, force: true });
    upstream.close();
    hub.close();
  }
});

test("templates/ui/scenario.yaml validates cleanly and @testlab/cli top-level load never evaluates @playwright/test", () => {
  const uiTemplateDir = path.resolve(__dirname, "../../templates/ui");
  const templateRes = validateScenarioDirectory(uiTemplateDir, { allowDirNameMismatch: true });
  assert.equal(templateRes.ok, true, JSON.stringify(templateRes.errors));
  assert.equal(templateRes.manifest?.ui_stages?.length, 1);

  // Verify zero static runtime import of @playwright/test or @testlab/playwright root in compiled dist/*.js
  for (const distFile of [
    "cli.js",
    "index.js",
    "validate.js",
    "publish.js",
    "auth-client.js",
    "mode-a-multiplexer.js",
    "ui-record.js",
  ]) {
    const jsText = readFileSync(path.resolve(__dirname, "../dist", distFile), "utf8");
    assert.doesNotMatch(
      jsText,
      /^\s*import\b[^(\n]*from\s+["']@playwright\/test["']/m,
      `${distFile} must not have a static top-level import of @playwright/test`,
    );
    assert.doesNotMatch(
      jsText,
      /^\s*import\b[^(\n]*from\s+["']@testlab\/playwright["']/m,
      `${distFile} must only statically import @testlab/playwright/compiler, never @testlab/playwright root`,
    );
  }
});

test("Final Fix Wave (Important #1 & #3): Mode A persists stages added AFTER manual saveNow() and always closes Hub session on exit/error; invalid --webgl-profile fails closed with exit code 2", async () => {
  const { parseWebGlProfileFlag } = await import("../dist/index.js");
  const { spawnSync } = await import("node:child_process");

  // 1. Important #3: parseWebGlProfileFlag & CLI binary reject invalid --webgl-profile fail-closed with exit code 2
  assert.equal(parseWebGlProfileFlag(undefined), "swiftshader");
  assert.equal(parseWebGlProfileFlag("swiftshader"), "swiftshader");
  assert.equal(parseWebGlProfileFlag("nvidia_egl"), "nvidia_egl");
  assert.throws(() => parseWebGlProfileFlag("nvidia-egl"), /--webgl-profile/);

  const badCliRun = spawnSync(
    process.execPath,
    [
      path.resolve(__dirname, "../dist/cli.js"),
      "ui",
      "record",
      "sc-invalid-gl",
      "--webgl-profile",
      "nvidia-egl",
    ],
    { encoding: "utf8" },
  );
  assert.equal(badCliRun.status, 2);
  assert.match(badCliRun.stderr, /--webgl-profile/);

  // 2. Important #1: saveNow() followed by recording Stage 2 + window close persists Stage 2 AND closes Hub session;
  //    saveNow() with NO further edits + window close closes Hub session via DELETE without duplicate save-version;
  //    error inside browserDriver closes Hub session via DELETE in finally!
  const root = mkdtempSync(path.join(tmpdir(), "fmv-mode-a-save-digest-"));
  const hubCalls: Array<{ method: string; url: string; body: any }> = [];
  let nextRecNum = 0;

  const upstream = http.createServer((req, res) => {
    if (req.url === "/v2/sessions/current") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify({ session_id: "s1", current: true }));
      return;
    }
    if (req.url === "/v2/sessions/current/mesh") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify({ revision: 0 }));
      return;
    }
    if (req.url === "/v2/sessions/current/simulation/runs/current") {
      res.writeHead(404).end();
      return;
    }
    if (req.url === "/v2/sessions/current/model/script") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify({ source: "import fullmag as fm\n" }));
      return;
    }
    res.writeHead(200, { "content-type": "application/json" });
    res.end("{}");
  });

  const hub = http.createServer(async (req, res) => {
    const chunks: Buffer[] = [];
    for await (const c of req) chunks.push(c as Buffer);
    const raw = Buffer.concat(chunks).toString("utf8");
    const body = raw ? JSON.parse(raw) : null;
    hubCalls.push({ method: req.method ?? "GET", url: req.url ?? "", body });

    if (req.method === "POST" && req.url === "/api/ui-recorder/sessions") {
      nextRecNum += 1;
      res.writeHead(201, { "content-type": "application/json" });
      res.end(JSON.stringify({ session: { recorder_session_id: `rec_${nextRecNum}` } }));
      return;
    }
    if (req.method === "POST" && req.url?.endsWith("/save-version")) {
      res.writeHead(201, { "content-type": "application/json" });
      res.end(JSON.stringify({ version: { version_id: `sc@v${hubCalls.length}` } }));
      return;
    }
    res.writeHead(200, { "content-type": "application/json" });
    res.end(JSON.stringify({ ok: true }));
  });

  await new Promise<void>((r) => upstream.listen(0, "127.0.0.1", r));
  await new Promise<void>((r) => hub.listen(0, "127.0.0.1", r));
  const upstreamUrl = `http://127.0.0.1:${(upstream.address() as { port: number }).port}`;
  const hubUrl = `http://127.0.0.1:${(hub.address() as { port: number }).port}`;

  try {
    // Subcase 2a: Manual saveNow() after Stage 1, then record Stage 2, then close browser without finishSession()
    const dirA = path.join(root, "scen-a");
    await runModeAUiRecorder({
      scenarioId: "scen-a",
      targetUrl: upstreamUrl,
      offlineDir: dirA,
      hubUrl,
      token: "fmv_tok",
      browserDriver: async ({ host, saveNow }) => {
        await host.handleWireCommand({ type: "seal_pending_stage_now", title: "Etap 1" });
        await saveNow();
        await host.handleWireCommand({ type: "seal_pending_stage_now", title: "Etap 2 po zapisie" });
      },
    });
    const savedManifestA = YAML.parse(readFileSync(path.join(dirA, "scenario.yaml"), "utf8")) as {
      ui_stages: Array<{ title: string }>;
    };
    assert.equal(savedManifestA.ui_stages.length, 2);
    assert.equal(savedManifestA.ui_stages[1]?.title, "Etap 2 po zapisie");
    const rec1Saves = hubCalls.filter(
      (c) => c.method === "POST" && c.url === "/api/ui-recorder/sessions/rec_1/save-version",
    );
    assert.equal(rec1Saves.length, 2);
    assert.equal(rec1Saves[0]?.body.close_session, false);
    assert.equal(rec1Saves[1]?.body.close_session, true);
    assert.equal(rec1Saves[1]?.body.ui_stages.length, 2);

    // Subcase 2b: Manual saveNow() after Stage 1, ZERO new edits, then close browser -> no duplicate save-version, DELETE sent!
    const dirB = path.join(root, "scen-b");
    await runModeAUiRecorder({
      scenarioId: "scen-b",
      targetUrl: upstreamUrl,
      offlineDir: dirB,
      hubUrl,
      token: "fmv_tok",
      browserDriver: async ({ host, saveNow }) => {
        await host.handleWireCommand({ type: "seal_pending_stage_now", title: "Tylko Etap 1" });
        await saveNow();
      },
    });
    const rec2Saves = hubCalls.filter(
      (c) => c.method === "POST" && c.url === "/api/ui-recorder/sessions/rec_2/save-version",
    );
    const rec2Deletes = hubCalls.filter(
      (c) => c.method === "DELETE" && c.url === "/api/ui-recorder/sessions/rec_2",
    );
    assert.equal(rec2Saves.length, 1);
    assert.equal(rec2Deletes.length, 1);

    // Subcase 2c: Browser launch / driver error -> finally still closes Hub session via DELETE!
    await assert.rejects(
      () =>
        runModeAUiRecorder({
          scenarioId: "scen-c",
          targetUrl: upstreamUrl,
          hubUrl,
          token: "fmv_tok",
          browserDriver: async () => {
            throw new Error("SIMULATED_BROWSER_CRASH");
          },
        }),
      /SIMULATED_BROWSER_CRASH/,
    );
    const rec3Deletes = hubCalls.filter(
      (c) => c.method === "DELETE" && c.url === "/api/ui-recorder/sessions/rec_3",
    );
    assert.equal(rec3Deletes.length, 1);
  } finally {
    rmSync(root, { recursive: true, force: true });
    upstream.close();
    hub.close();
  }
});


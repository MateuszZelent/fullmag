import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import http from "node:http";
import test from "node:test";

import {
  createUiRecorderWorkerLoop,
  createUiRunnerLoop,
  dispatchRemoteInputToCdp,
  resolveCdpVirtualKeyCode,
  UiWorkerBrowserMutex,
  WORKER_TUNNEL_MAX_WS_PAYLOAD_BYTES,
} from "../dist/index.js";

const RFC6455_GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

test("resolveCdpVirtualKeyCode and dispatchRemoteInputToCdp populate fallback windowsVirtualKeyCode for Backspace, Delete, Enter, Tab, Escape, Arrows, and ASCII keys", async () => {
  assert.equal(resolveCdpVirtualKeyCode({ key: "Backspace", code: "Backspace" }), 8);
  assert.equal(resolveCdpVirtualKeyCode({ key: "Tab", code: "Tab" }), 9);
  assert.equal(resolveCdpVirtualKeyCode({ key: "Enter", code: "Enter" }), 13);
  assert.equal(resolveCdpVirtualKeyCode({ key: "Escape", code: "Escape" }), 27);
  assert.equal(resolveCdpVirtualKeyCode({ key: " ", code: "Space" }), 32);
  assert.equal(resolveCdpVirtualKeyCode({ key: "ArrowLeft", code: "ArrowLeft" }), 37);
  assert.equal(resolveCdpVirtualKeyCode({ key: "ArrowUp", code: "ArrowUp" }), 38);
  assert.equal(resolveCdpVirtualKeyCode({ key: "ArrowRight", code: "ArrowRight" }), 39);
  assert.equal(resolveCdpVirtualKeyCode({ key: "ArrowDown", code: "ArrowDown" }), 40);
  assert.equal(resolveCdpVirtualKeyCode({ key: "Delete", code: "Delete" }), 46);
  assert.equal(resolveCdpVirtualKeyCode({ key: "a", code: "KeyA" }), 65);
  assert.equal(resolveCdpVirtualKeyCode({ key: "5", code: "Digit5" }), 53);
  assert.equal(
    resolveCdpVirtualKeyCode({ key: "Custom", code: "Custom", windowsVirtualKeyCode: 188 }),
    188,
  );
  assert.equal(WORKER_TUNNEL_MAX_WS_PAYLOAD_BYTES, 96 * 1024 * 1024);

  const calls: Array<{ method: string; params: Record<string, unknown> }> = [];
  const fakeCdp = {
    async send(method: string, params: Record<string, unknown> = {}) {
      calls.push({ method, params });
      return {};
    },
    on() {},
  };

  await dispatchRemoteInputToCdp(fakeCdp, {
    kind: "keydown",
    key: "Backspace",
    code: "Backspace",
  });
  assert.equal(calls[0]!.method, "Input.dispatchKeyEvent");
  assert.equal(calls[0]!.params.type, "rawKeyDown");
  assert.equal(calls[0]!.params.windowsVirtualKeyCode, 8);
  assert.equal(calls[0]!.params.nativeVirtualKeyCode, 8);
});

test("createUiRecorderWorkerLoop shares UiWorkerBrowserMutex with createUiRunnerLoop, claims Mode B session, runs CDP tunnel, and closes browser in finally", async () => {
  const browserMutex = new UiWorkerBrowserMutex();
  let recorderClaimPolls = 0;
  let batchClaimPolls = 0;
  let sessionClaimed = false;
  let targetClosedCount = 0;
  let tunnelUpgraded = false;
  const serverSockets = new Set<import("node:stream").Duplex>();

  const hubServer = http.createServer((req, res) => {
    if (req.method === "POST" && req.url === "/api/workers/register") {
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(
        JSON.stringify({
          worker: {
            worker_id: "runner-ui-test",
            worker_type: "runner-ui",
            node_id: "eos",
            supported_modes: ["ui"],
            capabilities: ["chromium"],
            status: "online",
            last_seen_at: new Date().toISOString(),
          },
        }),
      );
      return;
    }
    if (req.method === "POST" && req.url === "/api/workers/claim") {
      batchClaimPolls += 1;
      res.writeHead(204);
      res.end();
      return;
    }
    if (req.method === "POST" && req.url === "/api/workers/ui-recorder/claim") {
      recorderClaimPolls += 1;
      if (!sessionClaimed) {
        sessionClaimed = true;
        res.writeHead(200, { "Content-Type": "application/json" });
        res.end(
          JSON.stringify({
            claimed: true,
            session: {
              recorder_session_id: "uirec_loop_1",
              scenario_id: "ui-smoke",
              base_version_id: null,
              mode: "remote_stream",
              node_id: "eos",
              slot_id: null,
              target_commit_sha: "3a754a6cd3dc028b87e8f545dd4eccb2231656fd",
              webgl_profile: "nvidia_egl",
              viewport_spec: "1440x900",
              seal_modifier: "ctrl",
              background_tracking: "track",
              status: "dirty_prep",
              auto_seed_captured: false,
              draft_ui_seed: null,
              draft_ui_stages: [],
              custom_blocks: {},
              owner_user_id: "usr_alice",
              lease_expires_at: new Date(Date.now() + 900_000).toISOString(),
              created_at: new Date().toISOString(),
              updated_at: new Date().toISOString(),
            },
            target_url: "http://control-room.internal:3000",
            backend_api_url: "http://control-room-backend.internal:8081",
            tunnel_ws_path: "/api/workers/ui-recorder/sessions/uirec_loop_1/tunnel",
          }),
        );
        return;
      }
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(
        JSON.stringify({
          claimed: false,
          session: null,
          target_url: null,
          tunnel_ws_path: null,
        }),
      );
      return;
    }
    res.writeHead(404);
    res.end();
  });

  let activeTunnelSocket: import("node:stream").Duplex | null = null;
  hubServer.on("upgrade", (req, socket) => {
    serverSockets.add(socket);
    socket.once("close", () => serverSockets.delete(socket));
    const key = String(req.headers["sec-websocket-key"] ?? "").trim();
    const accept = createHash("sha1").update(`${key}${RFC6455_GUID}`, "utf8").digest("base64");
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
    tunnelUpgraded = true;
    activeTunnelSocket = socket;
  });

  await new Promise<void>((resolve) => hubServer.listen(0, "127.0.0.1", resolve));
  const port = (hubServer.address() as { port: number }).port;
  const baseUrl = `http://127.0.0.1:${port}`;

  // Hold the mutex initially to simulate an active batch UI run -> neither recorder nor batch claim should steal browser!
  const releaseInitialBatchHold = browserMutex.tryAcquire()!;
  assert.ok(releaseInitialBatchHold);
  assert.equal(browserMutex.isBusy, true);

  let factoryCalledWithProfile: string | null = null;
  let factoryCalledWithTargetUrl: string | null = null;

  const batchLoop = createUiRunnerLoop({
    baseUrl,
    workerId: "runner-ui-test",
    workerToken: "fmv_worker_ui_secret",
    pollIntervalMs: 40,
    browserMutex,
  });

  const recorderLoop = createUiRecorderWorkerLoop({
    baseUrl,
    workerId: "runner-ui-test",
    workerToken: "fmv_worker_ui_secret",
    nodeId: "eos",
    pollIntervalMs: 40,
    browserMutex,
    logger: () => {},
    browserSessionFactory: async (session, targetUrl) => {
      factoryCalledWithProfile = session.webgl_profile;
      factoryCalledWithTargetUrl = `${targetUrl}|${session.backend_api_url ?? ""}`;
      return {
        cdpSession: {
          async send() {
            return {};
          },
          on() {},
          off() {},
        },
        viewport: { width: 1440, height: 900 },
        async close() {
          targetClosedCount += 1;
        },
      };
    },
  });

  const recorderTask = recorderLoop.start();
  const batchTask = batchLoop.start();

  try {
    await new Promise((r) => setTimeout(r, 100));
    // While browserMutex is held, neither loop may claim new browser work!
    assert.equal(recorderClaimPolls, 0);
    assert.equal(batchClaimPolls, 0);

    // Release mutex -> recorderLoop claims uirec_loop_1 and holds browserMutex while tunnel is active!
    releaseInitialBatchHold();

    const deadline = Date.now() + 3000;
    while (!tunnelUpgraded && Date.now() < deadline) {
      await new Promise((r) => setTimeout(r, 15));
    }
    assert.equal(tunnelUpgraded, true);
    assert.equal(factoryCalledWithProfile, "nvidia_egl");
    assert.equal(
      factoryCalledWithTargetUrl,
      "http://control-room.internal:3000|http://control-room-backend.internal:8081",
    );
    assert.equal(browserMutex.isBusy, true);
    // Batch UI runner must NOT poll /api/workers/claim while Mode B recorder session holds browserMutex!
    const batchPollsDuringRecorder = batchClaimPolls;
    await new Promise((r) => setTimeout(r, 90));
    assert.equal(batchClaimPolls, batchPollsDuringRecorder);

    // Hub closes the tunnel socket -> recorderLoop must invoke openedTarget.close() in finally and release browserMutex!
    activeTunnelSocket?.destroy();
    const closeDeadline = Date.now() + 3000;
    while ((targetClosedCount < 1 || browserMutex.isBusy) && Date.now() < closeDeadline) {
      await new Promise((r) => setTimeout(r, 15));
    }
    assert.equal(targetClosedCount, 1);
    assert.equal(browserMutex.isBusy, false);
  } finally {
    recorderLoop.stop();
    batchLoop.stop();
    await Promise.allSettled([recorderTask, batchTask]);
    for (const sock of serverSockets) {
      sock.destroy();
    }
    hubServer.closeAllConnections();
    await new Promise<void>((resolve) => hubServer.close(() => resolve()));
  }
});

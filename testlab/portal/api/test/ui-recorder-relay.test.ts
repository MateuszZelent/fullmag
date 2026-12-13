import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";
import test from "node:test";

import { TestLabStore } from "@testlab/orchestration";
import {
  dispatchRemoteInputToCdp,
  encodeCdpInputModifiers,
  UiRecorderWorkerSessionRunner,
} from "../../../workers/ui/dist/recorder-worker.js";
import { createPortalServer } from "../dist/server.js";
import {
  acceptWebSocketUpgrade,
  computeWebSocketAcceptKey,
  connectOutboundWebSocket,
  DEFAULT_RECORDER_IDLE_TIMEOUT_MS,
  DEFAULT_WORKER_TUNNEL_MAX_WS_PAYLOAD_BYTES,
  UiRecorderRelayHub,
} from "../dist/ui-recorder-relay.js";

test("computeWebSocketAcceptKey matches RFC 6455 §1.3 SHA-1 test vector (Ruling P3-R6)", () => {
  assert.equal(
    computeWebSocketAcceptKey("dGhlIHNhbXBsZSBub25jZQ=="),
    "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=",
  );
  assert.equal(DEFAULT_RECORDER_IDLE_TIMEOUT_MS, 15 * 60 * 1000);
});

test("UiRecorderRelayHub pairs worker outbound tunnel with owner client and drops intermediate screencast frames until ACK", () => {
  const relay = new UiRecorderRelayHub();
  const clientReceived: string[] = [];
  relay.registerSession({ recorderSessionId: "rec_1", ownerUserId: "usr_alice" });
  relay.attachClient("rec_1", "usr_alice", (msg) => clientReceived.push(String(msg)));
  assert.throws(
    () => relay.attachClient("rec_1", "usr_mallory", () => {}),
    /FORBIDDEN_RECORDER_OWNER/,
  );

  relay.attachWorkerTunnel("rec_1", () => {});
  relay.forwardWorkerFrame("rec_1", "frame_1");
  relay.forwardWorkerFrame("rec_1", "frame_2_dropped_while_1_unacked");
  relay.forwardWorkerFrame("rec_1", "frame_3_latest_queued");
  assert.deepEqual(clientReceived, ["frame_1"]);

  relay.ackClientFrame("rec_1");
  assert.deepEqual(clientReceived, ["frame_1", "frame_3_latest_queued"]);

  // Next frame while frame_3 is still un-ACKed queues into the single slot
  relay.forwardWorkerFrame("rec_1", "frame_4_queued");
  assert.deepEqual(clientReceived, ["frame_1", "frame_3_latest_queued"]);
  relay.ackClientFrame("rec_1");
  assert.deepEqual(clientReceived, ["frame_1", "frame_3_latest_queued", "frame_4_queued"]);
  relay.ackClientFrame("rec_1");

  // Once idle (0 in-flight), next frame is delivered immediately
  relay.forwardWorkerFrame("rec_1", "frame_5_immediate");
  assert.deepEqual(clientReceived, [
    "frame_1",
    "frame_3_latest_queued",
    "frame_4_queued",
    "frame_5_immediate",
  ]);
  relay.closeAll();
});

test("UiRecorderRelayHub forwards JSON control/stage events and client commands reliably without dropping and enforces 15-min idle timeout", () => {
  let fakeNow = 1_000_000;
  const expiredIds: string[] = [];
  const relay = new UiRecorderRelayHub({
    nowFn: () => fakeNow,
    onIdleExpire: (id) => expiredIds.push(id),
  });

  const clientMessages: string[] = [];
  const workerMessages: string[] = [];
  relay.registerSession({ recorderSessionId: "rec_ctrl", ownerUserId: "usr_alice" });
  relay.attachClient("rec_ctrl", "usr_alice", (msg) => clientMessages.push(String(msg)));
  relay.attachWorkerTunnel("rec_ctrl", (msg) => workerMessages.push(String(msg)));

  // Saturate screencast frame backpressure
  relay.forwardWorkerFrame("rec_ctrl", "jpeg_in_flight");
  relay.forwardWorkerFrame("rec_ctrl", "jpeg_queued");

  // Non-frame JSON events and client commands must NOT be dropped even while screencast is backpressured
  relay.forwardWorkerEvent("rec_ctrl", JSON.stringify({ type: "stage_sealed", stageId: "stage_1" }));
  relay.forwardWorkerEvent("rec_ctrl", JSON.stringify({ type: "drift_detected", rev: 4 }));
  relay.forwardClientCommand(
    "rec_ctrl",
    "usr_alice",
    JSON.stringify({ type: "cdp_input", kind: "pointerdown", x: 400, y: 300, modifiers: 2 }),
  );
  relay.forwardClientCommand(
    "rec_ctrl",
    "usr_alice",
    JSON.stringify({ type: "recorder_command", command: { type: "seal_pending_stage_now" } }),
  );

  assert.throws(
    () =>
      relay.forwardClientCommand(
        "rec_ctrl",
        "usr_mallory",
        JSON.stringify({ type: "recorder_command", command: { type: "clear_pending_setup_actions" } }),
      ),
    /FORBIDDEN_RECORDER_OWNER/,
  );

  assert.equal(clientMessages.length, 3);
  assert.equal(clientMessages[0], "jpeg_in_flight");
  assert.match(clientMessages[1]!, /"stage_sealed"/);
  assert.match(clientMessages[2]!, /"drift_detected"/);
  assert.equal(workerMessages.length, 2);
  assert.match(workerMessages[0]!, /"cdp_input"/);
  assert.match(workerMessages[1]!, /"seal_pending_stage_now"/);

  // Advance 14 minutes -> still active
  fakeNow += 14 * 60 * 1000;
  assert.deepEqual(relay.sweepIdleSessions(), []);
  assert.deepEqual(expiredIds, []);

  // Advance past 15 minutes since last activity -> expired and cleaned up
  fakeNow += 61 * 1000;
  assert.deepEqual(relay.sweepIdleSessions(), ["rec_ctrl"]);
  assert.deepEqual(expiredIds, ["rec_ctrl"]);
  assert.throws(
    () => relay.attachClient("rec_ctrl", "usr_alice", () => {}),
    /RECORDER_SESSION_NOT_FOUND/,
  );
  relay.closeAll();
});

test("encodeCdpInputModifiers and dispatchRemoteInputToCdp handle Alt=1, Ctrl=2, Meta=4, Shift=8, wheel, keydown/keyup, and paste", async () => {
  assert.equal(encodeCdpInputModifiers({}), 0);
  assert.equal(encodeCdpInputModifiers({ altKey: true }), 1);
  assert.equal(encodeCdpInputModifiers({ ctrlKey: true }), 2);
  assert.equal(encodeCdpInputModifiers({ metaKey: true }), 4);
  assert.equal(encodeCdpInputModifiers({ shiftKey: true }), 8);
  assert.equal(
    encodeCdpInputModifiers({ altKey: true, ctrlKey: true, metaKey: true, shiftKey: true }),
    15,
  );

  const calls: Array<{ method: string; params: Record<string, unknown> }> = [];
  const fakeCdp = {
    async send(method: string, params: Record<string, unknown> = {}) {
      calls.push({ method, params });
      return {};
    },
    on() {},
  };

  await dispatchRemoteInputToCdp(fakeCdp, {
    kind: "wheel",
    x: 1500,
    y: -20,
    deltaX: 0,
    deltaY: 120,
    altKey: true,
  });
  assert.equal(calls[0]!.method, "Input.dispatchMouseEvent");
  assert.equal(calls[0]!.params.type, "mouseWheel");
  assert.equal(calls[0]!.params.x, 1440);
  assert.equal(calls[0]!.params.y, 0);
  assert.equal(calls[0]!.params.modifiers, 1);

  await dispatchRemoteInputToCdp(fakeCdp, {
    kind: "keydown",
    key: "Enter",
    code: "Enter",
    ctrlKey: true,
  });
  assert.equal(calls[1]!.method, "Input.dispatchKeyEvent");
  assert.equal(calls[1]!.params.type, "rawKeyDown");
  assert.equal(calls[1]!.params.modifiers, 2);

  await dispatchRemoteInputToCdp(fakeCdp, {
    kind: "paste",
    text: "860e3",
  });
  assert.equal(calls[2]!.method, "Input.insertText");
  assert.equal(calls[2]!.params.text, "860e3");
});

test("RFC 6455 socket handles 16-bit (20 KiB) & 64-bit (80 KiB) frames, ping/pong, and maxPayloadBytes 1009 guard", async () => {
  const received: Array<{ len: number; isBinary: boolean }> = [];
  const rawSockets = new Set<import("node:stream").Duplex>();
  const rawServer = http.createServer();
  rawServer.on("upgrade", (req, socket, head) => {
    rawSockets.add(socket);
    socket.once("close", () => rawSockets.delete(socket));
    const conn = acceptWebSocketUpgrade(req, socket, head, { maxPayloadBytes: 100_000 });
    if (!conn) return;
    conn.onMessage((msg, isBinary) => {
      const len = typeof msg === "string" ? Buffer.byteLength(msg) : msg.byteLength;
      received.push({ len, isBinary });
      conn.sendPayload(msg);
    });
  });

  await new Promise<void>((resolve) => rawServer.listen(0, "127.0.0.1", resolve));
  const port = (rawServer.address() as { port: number }).port;
  try {
    const client = await connectOutboundWebSocket(`ws://127.0.0.1:${port}/echo`, {
      maxPayloadBytes: 200_000,
    });
    const echoed: number[] = [];
    let closedCode: number | null = null;
    client.onMessage((msg) => {
      echoed.push(typeof msg === "string" ? Buffer.byteLength(msg) : msg.byteLength);
    });
    client.onClose((code) => {
      closedCode = code;
    });

    client.ping(Buffer.from("hb"));
    client.sendText("x".repeat(20_000)); // 16-bit extended length (126)
    client.sendBinary(Buffer.alloc(80_000, 0xab)); // 64-bit extended length (127)

    await waitForCondition(() => echoed.length === 2, 15_000);
    assert.deepEqual(echoed, [20_000, 80_000]);
    assert.deepEqual(received, [
      { len: 20_000, isBinary: false },
      { len: 80_000, isBinary: true },
    ]);

    // Exceeding maxPayloadBytes (100_000) closes connection with 1009
    client.sendText("z".repeat(120_000));
    await waitForCondition(() => closedCode !== null, 15_000);
    assert.equal(closedCode, 1009);
  } finally {
    for (const sock of rawSockets) {
      sock.destroy();
    }
    rawServer.closeAllConnections();
    await new Promise<void>((resolve) => rawServer.close(() => resolve()));
  }
});

test("Mode B end-to-end HTTP+WS integration: session reservation (browser_session + nvidia_egl gpu_uuid), claim, outbound worker CDP tunnel, client WS backpressure, and save-version compilation", async () => {
  const tmpDir = mkdtempSync(path.join(os.tmpdir(), "fmv-ui-rec-e2e-"));
  const store = new TestLabStore({
    dbPath: path.join(tmpDir, "hub.sqlite"),
    artifactsDir: path.join(tmpDir, "artifacts"),
  });

  const server = createPortalServer({
    store,
    authMode: "github_oauth",
    githubOAuth: {
      clientId: "cid",
      clientSecret: "csec",
      repo: "org/fullmag",
      allowedUsers: ["alice", "bob"],
      adminUsers: ["admin"],
      sessionSecret: "0123456789abcdef0123456789abcdef",
      sessionTtlSeconds: 3600,
    },
  });

  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const addr = server.address() as { port: number };
  const baseUrl = `http://127.0.0.1:${addr.port}`;
  const wsBaseUrl = `ws://127.0.0.1:${addr.port}`;

  try {
    // Seed users, sessions, runner node with NVIDIA GPU, and worker:ui Bearer token
    const alice = store.upsertGitHubUser({
      github_id: 101,
      github_login: "alice",
      is_bootstrap_admin: false,
    });
    const bob = store.upsertGitHubUser({
      github_id: 102,
      github_login: "bob",
      is_bootstrap_admin: false,
    });
    const aliceSess = store.createUserSession(alice.user_id, 3600);
    const bobSess = store.createUserSession(bob.user_id, 3600);

    const workerUiToken = store.createApiToken({
      owner_user_id: alice.user_id,
      label: "runner-ui-eos",
      scopes: ["worker:ui"],
      worker_id: "worker-ui-1",
      worker_type: "runner-ui",
    });

    store.registerWorker({
      worker_id: "worker-ui-1",
      worker_type: "runner-ui",
      node_id: "eos",
      supported_modes: ["ui"],
      capabilities: ["chromium", "playwright", "nvidia-egl"],
      environment_ids: ["env-fullmag-ui"],
      gpu_devices: [
        {
          index: 0,
          uuid: "GPU-11111111-2222-3333-4444-555555555555",
          model: "NVIDIA RTX 4090",
          total_vram_mib: 24576,
        },
      ],
    });

    // Create a UI scenario with an existing custom block on stage_1
    const initialSpec = [
      'import { test } from "@playwright/test";',
      "",
      "// @testlab-custom-start:preamble",
      "// custom preamble marker",
      "// @testlab-custom-end:preamble",
      "",
      'test("initial", async ({ page }) => {',
      "  // @testlab-custom-start:stage_1",
      '  await page.evaluate(() => "preserve_me_stage_1");',
      "  // @testlab-custom-end:stage_1",
      "});",
      "",
      "// @testlab-custom-start:epilogue",
      "// @testlab-custom-end:epilogue",
      "",
    ].join("\n");

    const created = store.createScenarioDraft({
      scenario_id: "ui-mode-b-e2e",
      title: "Control Room Mode B Stage Studio E2E",
      goal: "Verify Mode B outbound WSS recorder relay and stage compilation",
      author: "alice",
      mode: "ui",
      ui_scope: "interface_and_solver",
      target: "fullmag-control-room",
      profile: "fullmag-chromium",
      webgl_profile: "nvidia_egl",
      entrypoint_source: initialSpec,
      steps: [{ step_id: "stage_1", action: "Initial step" }],
      assertions: [
        {
          assertion_id: "a1",
          step_id: "stage_1",
          kind: "ui.visible",
          locator: { test_id: "viewport-3d" },
          expected: true,
        },
        {
          assertion_id: "a2",
          step_id: "stage_1",
          kind: "solver.completed",
        },
      ],
    });

    // 1. Alice starts a Mode B recording session with webgl_profile = "nvidia_egl"
    const createRes = await fetch(`${baseUrl}/api/ui-recorder/sessions`, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        Cookie: `fmv_session=${aliceSess.rawToken}`,
      },
      body: JSON.stringify({
        scenario_id: created.scenario_id,
        base_version_id: created.latest_version.version_id,
        mode: "remote_stream",
        node_id: "eos",
        environment_id: "env-fullmag-ui",
        target_commit_sha: "3a754a6cd3dc028b87e8f545dd4eccb2231656fd",
        webgl_profile: "nvidia_egl",
      }),
    });
    assert.equal(createRes.status, 201);
    const createJson = (await createRes.json()) as {
      session: {
        recorder_session_id: string;
        status: string;
        webgl_profile: string;
        owner_user_id: string;
      };
    };
    const recId = createJson.session.recorder_session_id;
    assert.equal(createJson.session.status, "provisioning");
    assert.equal(createJson.session.webgl_profile, "nvidia_egl");
    assert.equal(createJson.session.owner_user_id, alice.user_id);

    // 2. Concurrent Mode B session on the same browser_session / GPU must be blocked (409 RESOURCE_BUSY)
    const conflictRes = await fetch(`${baseUrl}/api/ui-recorder/sessions`, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        Cookie: `fmv_session=${aliceSess.rawToken}`,
      },
      body: JSON.stringify({
        scenario_id: created.scenario_id,
        mode: "remote_stream",
        node_id: "eos",
        environment_id: "env-fullmag-ui",
        target_commit_sha: "3a754a6cd3dc028b87e8f545dd4eccb2231656fd",
        webgl_profile: "nvidia_egl",
      }),
    });
    assert.equal(conflictRes.status, 409);

    // 3. GET /api/ui-recorder/sessions/:id returns persisted session
    const getRes = await fetch(`${baseUrl}/api/ui-recorder/sessions/${recId}`, {
      headers: { Cookie: `fmv_session=${aliceSess.rawToken}` },
    });
    assert.equal(getRes.status, 200);

    // 4. Worker claims the session via POST /api/workers/ui-recorder/claim
    const claimRes = await fetch(`${baseUrl}/api/workers/ui-recorder/claim`, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        Authorization: `Bearer ${workerUiToken.rawToken}`,
      },
      body: JSON.stringify({
        worker_id: "worker-ui-1",
        node_id: "eos",
      }),
    });
    assert.equal(claimRes.status, 200);
    const claimJson = (await claimRes.json()) as {
      claimed: boolean;
      session: { recorder_session_id: string; status: string } | null;
      tunnel_ws_path: string;
    };
    assert.equal(claimJson.claimed, true);
    assert.equal(claimJson.session?.recorder_session_id, recId);
    assert.equal(claimJson.session?.status, "dirty_prep");

    // 5. Security checks on WebSocket upgrades:
    // 5a. Cross-site Sec-Fetch-Site on client WS must be rejected (403)
    await assert.rejects(
      () =>
        connectOutboundWebSocket(`${wsBaseUrl}/api/ui-recorder/sessions/${recId}/client`, {
          headers: {
            Cookie: `fmv_session=${aliceSess.rawToken}`,
            "Sec-Fetch-Site": "cross-site",
          },
        }),
      /403/,
    );
    // 5b. Non-owner Bob attempting to attach to Alice's recorder session WS must be rejected (403)
    await assert.rejects(
      () =>
        connectOutboundWebSocket(`${wsBaseUrl}/api/ui-recorder/sessions/${recId}/client`, {
          headers: {
            Cookie: `fmv_session=${bobSess.rawToken}`,
          },
        }),
      /403/,
    );
    // 5c. Worker tunnel without valid Bearer worker:ui token must be rejected (401)
    await assert.rejects(
      () =>
        connectOutboundWebSocket(
          `${wsBaseUrl}/api/workers/ui-recorder/sessions/${recId}/tunnel`,
          {},
        ),
      /401/,
    );

    // 6. Connect owner Alice client WS + start UiRecorderWorkerSessionRunner with fake CDP session
    const cdpCalls: Array<{ method: string; params: Record<string, unknown> }> = [];
    const cdpListeners = new Map<string, Array<(payload: any) => void>>();
    const fakeCdp = {
      async send(method: string, params: Record<string, unknown> = {}) {
        cdpCalls.push({ method, params });
        return {};
      },
      on(event: string, listener: (payload: any) => void) {
        const list = cdpListeners.get(event) ?? [];
        list.push(listener);
        cdpListeners.set(event, list);
      },
      off(event: string, listener: (payload: any) => void) {
        const list = cdpListeners.get(event) ?? [];
        cdpListeners.set(
          event,
          list.filter((l) => l !== listener),
        );
      },
      emit(event: string, payload: any) {
        for (const listener of cdpListeners.get(event) ?? []) {
          listener(payload);
        }
      },
    };

    const clientWs = await connectOutboundWebSocket(
      `${wsBaseUrl}/api/ui-recorder/sessions/${recId}/client`,
      {
        headers: {
          Cookie: `fmv_session=${aliceSess.rawToken}`,
          Origin: baseUrl,
          "Sec-Fetch-Site": "same-origin",
        },
      },
    );

    const clientFrames: string[] = [];
    const clientJsonEvents: Array<Record<string, unknown>> = [];
    clientWs.onMessage((msg) => {
      if (typeof msg === "string") {
        const parsed = JSON.parse(msg) as Record<string, unknown>;
        if (parsed.type === "screencast_frame") {
          clientFrames.push(String(parsed.data));
        } else {
          clientJsonEvents.push(parsed);
        }
      } else {
        clientFrames.push(msg.toString("utf8"));
      }
    });

    const fmsBytes = Buffer.from("FMS_ARCHIVE_BINARY_PAYLOAD_V2", "utf8");
    const workerRunner = new UiRecorderWorkerSessionRunner({
      tunnelWsUrl: `${wsBaseUrl}${claimJson.tunnel_ws_path}`,
      workerBearerToken: workerUiToken.rawToken,
      cdpSession: fakeCdp,
      recorderHostOptions: {
        apiClient: {
          async getCurrentSession() {
            return { session_id: "sess_live_1" };
          },
          async getLatestSuccessfulMeshBuild() {
            return { build_id: "mesh_1", status: "completed" };
          },
          async getCurrentRun() {
            return null;
          },
          async exportSessionFmsBase64() {
            return fmsBytes.toString("base64");
          },
          async getWorkspaceBundle() {
            return { layout: { activeDock: "inspector" } };
          },
        },
        armOneShotTrustedPointerPassthrough: async () => {},
        dispatchTrustedClick: async () => {},
      },
    });

    await workerRunner.start();

    // Verify CDP Page.startScreencast(format: "jpeg", quality: 82) was called
    assert.ok(
      cdpCalls.some(
        (c) =>
          c.method === "Page.startScreencast" &&
          c.params.format === "jpeg" &&
          c.params.quality === 82,
      ),
      "Expected Page.startScreencast with format='jpeg', quality=82",
    );

    // Emit 3 rapid screencast frames from CDP -> verify 1 in-flight + latest queued backpressure over real WS!
    fakeCdp.emit("Page.screencastFrame", { data: "BASE64_JPEG_1", sessionId: 11, metadata: {} });
    fakeCdp.emit("Page.screencastFrame", { data: "BASE64_JPEG_2_DROP", sessionId: 12, metadata: {} });
    fakeCdp.emit("Page.screencastFrame", { data: "BASE64_JPEG_3_KEEP", sessionId: 13, metadata: {} });

    await waitForCondition(() => clientFrames.length >= 1, 15_000);
    assert.deepEqual(clientFrames, ["BASE64_JPEG_1"]);
    assert.ok(
      cdpCalls.some((c) => c.method === "Page.screencastFrameAck" && c.params.sessionId === 11),
    );

    // Client sends frame_ack -> frame 3 is flushed, frame 2 was dropped!
    clientWs.sendText(JSON.stringify({ type: "frame_ack" }));
    await waitForCondition(() => clientFrames.length >= 2, 15_000);
    assert.deepEqual(clientFrames, ["BASE64_JPEG_1", "BASE64_JPEG_3_KEEP"]);

    // Client sends Ctrl+Shift+Click cdp_input -> worker dispatches Input.dispatchMouseEvent with modifiers = 2 | 8 = 10
    clientWs.sendText(
      JSON.stringify({
        type: "cdp_input",
        event: {
          kind: "pointerdown",
          x: 640,
          y: 420,
          button: 0,
          buttons: 1,
          clickCount: 1,
          altKey: false,
          ctrlKey: true,
          metaKey: false,
          shiftKey: true,
        },
      }),
    );
    await waitForCondition(
      () => cdpCalls.some((c) => c.method === "Input.dispatchMouseEvent"),
      15_000,
    );
    const mouseCall = cdpCalls.find((c) => c.method === "Input.dispatchMouseEvent")!;
    assert.equal(mouseCall.params.type, "mousePressed");
    assert.equal(mouseCall.params.x, 640);
    assert.equal(mouseCall.params.y, 420);
    assert.equal(mouseCall.params.modifiers, 10);

    // Trigger Stage 0 Auto-Seed (.fms) + Stage 1 seal via recorder_command over client WS!
    clientWs.sendText(
      JSON.stringify({
        type: "recorder_command",
        command: {
          type: "seal_pending_stage_now",
          title: "Zbudowanie siatki i podgląd pola 3D",
        },
      }),
    );

    await waitForCondition(
      () =>
        clientJsonEvents.some(
          (ev) =>
            ev.type === "stage_sealed" ||
            (ev.type === "session_snapshot" &&
              Array.isArray((ev.snapshot as any)?.stages) &&
              (ev.snapshot as any).stages.length === 1),
        ),
      15_000,
    );

    // Wait for Hub to persist the synced draft_ui_stages & generated fixtures from the worker tunnel
    await waitForCondition(async () => {
      const check = await fetch(`${baseUrl}/api/ui-recorder/sessions/${recId}`, {
        headers: { Cookie: `fmv_session=${aliceSess.rawToken}` },
      });
      const body = (await check.json()) as {
        session: { auto_seed_captured: boolean; draft_ui_stages: unknown[] };
      };
      return body.session.auto_seed_captured && body.session.draft_ui_stages.length === 1;
    }, 15_000);

    // 7. Non-owner Bob cannot call save-version (403)
    const bobSave = await fetch(`${baseUrl}/api/ui-recorder/sessions/${recId}/save-version`, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        Cookie: `fmv_session=${bobSess.rawToken}`,
      },
      body: JSON.stringify({}),
    });
    assert.equal(bobSave.status, 403);

    // 8. Owner Alice saves new version -> compiles ui_stages -> scenario.spec.ts preserving custom block & base64: auto_seed.fms!
    const saveRes = await fetch(`${baseUrl}/api/ui-recorder/sessions/${recId}/save-version`, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        Cookie: `fmv_session=${aliceSess.rawToken}`,
      },
      body: JSON.stringify({}),
    });
    assert.equal(saveRes.status, 201);
    const saveJson = (await saveRes.json()) as {
      version: { version_id: string; package_files: string[] };
      compiled_spec: string;
      preserved_block_ids: string[];
      session: { status: string };
    };
    assert.ok(saveJson.compiled_spec.includes("preserve_me_stage_1"));
    assert.ok(saveJson.compiled_spec.includes("custom preamble marker"));
    assert.ok(saveJson.preserved_block_ids.includes("preamble"));
    assert.ok(saveJson.preserved_block_ids.includes("stage_1"));
    assert.ok(saveJson.version.package_files.includes("fixtures/auto_seed.fms"));
    assert.ok(saveJson.version.package_files.includes("fixtures/auto_seed.workspace.json"));
    assert.equal(saveJson.session.status, "closed");

    const savedFmsFile = store.readVersionPackageFile(
      saveJson.version.version_id,
      "fixtures/auto_seed.fms",
    );
    assert.ok(savedFmsFile?.content.startsWith("base64:"), "Ruling P3-R5: .fms must carry base64: prefix");

    await workerRunner.stop();
    clientWs.close();

    // 9. After save-version closed the session, resource_reservations (browser_session + gpu_uuid) are released!
    // Also verify CUSTOM_BLOCK_ORPHANED 409 guard when stage_1 (carrying custom block) is dropped without allow_drop_custom_blocks
    const nextSessRes = await fetch(`${baseUrl}/api/ui-recorder/sessions`, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        Cookie: `fmv_session=${aliceSess.rawToken}`,
      },
      body: JSON.stringify({
        scenario_id: created.scenario_id,
        base_version_id: saveJson.version.version_id,
        mode: "remote_stream",
        node_id: "eos",
        environment_id: "env-fullmag-ui",
        target_commit_sha: "3a754a6cd3dc028b87e8f545dd4eccb2231656fd",
        webgl_profile: "nvidia_egl",
      }),
    });
    assert.equal(nextSessRes.status, 201);
    const nextSessJson = (await nextSessRes.json()) as {
      session: { recorder_session_id: string };
    };
    const nextRecId = nextSessJson.session.recorder_session_id;

    const replacementStages = [
      {
        stage_id: "stage_2_only",
        title: "Nowy etap zastępujący stage_1",
        setup_actions: [],
        seal_action: { kind: "noop_seal", reason: "manual" },
        barriers: [],
        assertions: [],
        guardian_checkpoint: "quick",
      },
    ];
    const orphanConflictRes = await fetch(
      `${baseUrl}/api/ui-recorder/sessions/${nextRecId}/save-version`,
      {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          Cookie: `fmv_session=${aliceSess.rawToken}`,
        },
        body: JSON.stringify({
          ui_stages: replacementStages,
        }),
      },
    );
    assert.equal(orphanConflictRes.status, 409);
    const orphanConflictBody = (await orphanConflictRes.json()) as { code: string };
    assert.equal(orphanConflictBody.code, "CUSTOM_BLOCK_ORPHANED");

    const orphanConfirmedRes = await fetch(
      `${baseUrl}/api/ui-recorder/sessions/${nextRecId}/save-version`,
      {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          Cookie: `fmv_session=${aliceSess.rawToken}`,
        },
        body: JSON.stringify({
          ui_stages: replacementStages,
          allow_drop_custom_blocks: true,
        }),
      },
    );
    assert.equal(orphanConfirmedRes.status, 201);
  } finally {
    server.closeAllConnections();
    await new Promise<void>((resolve) => server.close(() => resolve()));
    store.close();
    rmSync(tmpDir, { recursive: true, force: true });
  }
});

test("Fix Round 1: passive screencast frames + frame_ack never reset 15-min idle reaper, active client input throttle-renews SQLite lease, fixtures are stripped from /client WS, and >12 MiB .fms syncs over 96 MiB /tunnel", async () => {
  assert.equal(DEFAULT_WORKER_TUNNEL_MAX_WS_PAYLOAD_BYTES, 96 * 1024 * 1024);

  // 1. Unit check: continuous passive frames + frame_ack do NOT defeat 15-min idle reaper,
  //    while real cdp_input throttle-calls onClientActivity every 30s and extends idle deadline.
  let fakeNow = 2_000_000;
  const expired: string[] = [];
  const activityRenewals: string[] = [];
  const relay = new UiRecorderRelayHub({
    nowFn: () => fakeNow,
    leaseRenewalThrottleMs: 30_000,
    onIdleExpire: (id) => expired.push(id),
    onClientActivity: (id) => activityRenewals.push(`${id}@${fakeNow}`),
  });

  const clientPayloads: string[] = [];
  relay.registerSession({ recorderSessionId: "rec_idle", ownerUserId: "usr_alice" });
  relay.attachClient("rec_idle", "usr_alice", (p) => clientPayloads.push(String(p)));
  relay.attachWorkerTunnel("rec_idle", () => {});

  // Event carrying multi-MB `fixtures` field must have `fixtures` stripped before forwarding/caching to client!
  relay.forwardWorkerEvent(
    "rec_idle",
    JSON.stringify({
      type: "session_snapshot",
      snapshot: { status: "recording" },
      fixtures: { "fixtures/auto_seed.fms": "base64:SHOULD_NEVER_REACH_BROWSER_CLIENT" },
    }),
  );
  assert.equal(clientPayloads.length, 1);
  assert.ok(!clientPayloads[0]!.includes("SHOULD_NEVER_REACH_BROWSER_CLIENT"));

  // Emit passive screencast frames + frame_ack every minute for 16 minutes WITHOUT user cdp_input:
  for (let minute = 1; minute <= 16; minute += 1) {
    fakeNow += 60 * 1000;
    relay.forwardWorkerFrame("rec_idle", `passive_frame_${minute}`);
    relay.forwardClientCommand("rec_idle", "usr_alice", JSON.stringify({ type: "frame_ack" }));
  }
  assert.deepEqual(activityRenewals, []);
  assert.deepEqual(relay.sweepIdleSessions(), ["rec_idle"]);
  assert.deepEqual(expired, ["rec_idle"]);

  // Now verify active user cdp_input extends idle timer AND throttles onClientActivity to >= 30s intervals
  relay.registerSession({ recorderSessionId: "rec_active", ownerUserId: "usr_alice" });
  relay.attachClient("rec_active", "usr_alice", () => {});
  relay.attachWorkerTunnel("rec_active", () => {});
  fakeNow += 10_000;
  relay.forwardClientCommand(
    "rec_active",
    "usr_alice",
    JSON.stringify({ type: "cdp_input", event: { kind: "pointermove", x: 10, y: 10 } }),
  );
  assert.equal(activityRenewals.length, 0); // < 30s since registration -> throttled
  fakeNow += 25_000;
  relay.forwardClientCommand(
    "rec_active",
    "usr_alice",
    JSON.stringify({ type: "cdp_input", event: { kind: "pointerdown", x: 10, y: 10 } }),
  );
  assert.equal(activityRenewals.length, 1); // >= 30s -> SQLite lease renewal callback fired!
  relay.closeAll();

  // 2. Integration check: >12 MiB binary .fms (~17.4 MiB Base64 > 16 MiB default WS limit) syncs over 96 MiB /tunnel
  //    without WS 1009 abort, client WS never receives `fixtures`, and touchUiRecorderSessionLease + claimNextAttempt expiry work!
  const tmpDir = mkdtempSync(path.join(os.tmpdir(), "fmv-ui-rec-r1-"));
  const store = new TestLabStore({
    dbPath: path.join(tmpDir, "hub.sqlite"),
    artifactsDir: path.join(tmpDir, "artifacts"),
  });
  const server = createPortalServer({ store, authMode: "none" });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const port = (server.address() as { port: number }).port;
  const baseUrl = `http://127.0.0.1:${port}`;
  const wsBaseUrl = `ws://127.0.0.1:${port}`;

  try {
    const alice = store.upsertGitHubUser({ github_id: 501, github_login: "alice" });
    const aliceRecorderToken = store.createApiToken({
      owner_user_id: alice.user_id,
      label: "alice-recorder-token",
      scopes: ["ui:recorder"],
    });
    const workerToken = store.createApiToken({
      owner_user_id: alice.user_id,
      label: "runner-ui-large-fms",
      scopes: ["worker:ui"],
      worker_id: "worker-ui-large",
      worker_type: "runner-ui",
    });

    const draft = store.createScenarioDraft({
      scenario_id: "ui-large-fms-r1",
      title: "Large 13 MiB FMS Tunnel Test",
      goal: "Verify >12 MiB .fms over 96 MiB /tunnel without leaking fixtures to /client",
      mode: "ui",
      ui_scope: "interface_only",
      target: "fullmag-control-room",
      profile: "fullmag-chromium",
      entrypoint_source: 'import { test } from "@playwright/test";\ntest("x", async () => {});\n',
      steps: [{ step_id: "stage_1", action: "Step" }],
      assertions: [
        {
          assertion_id: "a1",
          step_id: "stage_1",
          kind: "ui.visible",
          locator: { test_id: "root" },
          expected: true,
        },
      ],
    });

    // Verify expired idle recorder session is reaped automatically when claimNextAttempt or startAuthoringSession runs
    const shortSess = store.createUiRecorderSession({
      scenario_id: draft.scenario_id,
      mode: "remote_stream",
      environment_id: "env-fullmag-ui",
      owner_user_id: "local-operator",
      idle_timeout_s: 10,
    });
    // Force-expire lease_expires_at in the past and verify startAuthoringSession reaps it instead of throwing 409 RESOURCE_BUSY
    (store as any).db
      .prepare("UPDATE ui_recorder_sessions SET lease_expires_at = '2020-01-01T00:00:00.000Z' WHERE recorder_session_id = ?")
      .run(shortSess.recorder_session_id);
    const authSess = store.startAuthoringSession({
      scenario_id: draft.scenario_id,
      environment_id: "env-fullmag-ui",
      client_id: "cli-test",
    });
    assert.equal(store.getUiRecorderSession(shortSess.recorder_session_id)?.status, "closed");
    store.finishAuthoringSession(authSess.session_id);

    // Also verify claimNextAttempt reaps an expired idle recorder session before checking reservations
    const shortSess2 = store.createUiRecorderSession({
      scenario_id: draft.scenario_id,
      mode: "remote_stream",
      environment_id: "env-fullmag-ui",
      owner_user_id: "local-operator",
      idle_timeout_s: 10,
    });
    (store as any).db
      .prepare("UPDATE ui_recorder_sessions SET lease_expires_at = '2020-01-01T00:00:00.000Z' WHERE recorder_session_id = ?")
      .run(shortSess2.recorder_session_id);
    store.claimNextAttempt({
      worker_id: "worker-ui-large",
      worker_type: "runner-ui",
      supported_modes: ["ui"],
      capabilities: ["chromium"],
    });
    assert.equal(store.getUiRecorderSession(shortSess2.recorder_session_id)?.status, "closed");

    // Create live Mode B session and verify touchUiRecorderSessionLease extends SQLite lease
    const liveSess = store.createUiRecorderSession({
      scenario_id: draft.scenario_id,
      base_version_id: draft.latest_version.version_id,
      mode: "remote_stream",
      environment_id: "env-fullmag-ui",
      owner_user_id: alice.user_id,
      idle_timeout_s: 60,
    });
    const beforeLease = liveSess.lease_expires_at;
    assert.equal(store.touchUiRecorderSessionLease(liveSess.recorder_session_id, 900), true);
    const afterLease = store.getUiRecorderSession(liveSess.recorder_session_id)!.lease_expires_at;
    assert.ok(Date.parse(afterLease) > Date.parse(beforeLease));

    const clientWs = await connectOutboundWebSocket(
      `${wsBaseUrl}/api/ui-recorder/sessions/${liveSess.recorder_session_id}/client`,
      {
        headers: {
          Authorization: `Bearer ${aliceRecorderToken.rawToken}`,
          Origin: baseUrl,
          "Sec-Fetch-Site": "same-origin",
        },
      },
    );
    const rawClientTexts: string[] = [];
    clientWs.onMessage((msg) => {
      if (typeof msg === "string") rawClientTexts.push(msg);
    });

    // 13 MiB binary .fms -> ~17.33 MiB Base64 (> 16 MiB old WS limit, <= 64 MiB P3-R5 limit)
    const largeFmsBase64 = Buffer.alloc(13 * 1024 * 1024, 0x5a).toString("base64");
    const runner = new UiRecorderWorkerSessionRunner({
      tunnelWsUrl: `${wsBaseUrl}/api/workers/ui-recorder/sessions/${liveSess.recorder_session_id}/tunnel`,
      workerBearerToken: workerToken.rawToken,
      cdpSession: {
        async send() {
          return {};
        },
        on() {},
        off() {},
      },
      recorderHostOptions: {
        apiClient: {
          async getCurrentSession() {
            return { session_id: "sess_large" };
          },
          async getLatestSuccessfulMeshBuild() {
            return null;
          },
          async getCurrentRun() {
            return null;
          },
          async exportSessionFmsBase64() {
            return largeFmsBase64;
          },
          async getWorkspaceBundle() {
            return { layout: {} };
          },
        },
        armOneShotTrustedPointerPassthrough: async () => {},
        dispatchTrustedClick: async () => {},
      },
    });
    await runner.start();

    clientWs.sendText(
      JSON.stringify({
        type: "recorder_command",
        command: { type: "seal_pending_stage_now", title: "Etap z dużym archiwum 13 MiB .fms" },
      }),
    );

    await waitForCondition(() => {
      const s = store.getUiRecorderSession(liveSess.recorder_session_id);
      return Boolean(
        s?.auto_seed_captured &&
          s.draft_ui_stages.length === 1 &&
          rawClientTexts.some((t) => t.includes('"stage_sealed"')),
      );
    }, 15_000);

    // Browser client WS must have received stage_sealed without any multi-MB `fixtures` payload!
    assert.ok(rawClientTexts.some((t) => t.includes('"stage_sealed"')));
    assert.ok(rawClientTexts.every((t) => !t.includes('"fixtures/auto_seed.fms":')));

    const saveRes = await fetch(
      `${baseUrl}/api/ui-recorder/sessions/${liveSess.recorder_session_id}/save-version`,
      {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          Authorization: `Bearer ${aliceRecorderToken.rawToken}`,
        },
        body: JSON.stringify({}),
      },
    );
    assert.equal(saveRes.status, 201);
    await runner.stop();
    clientWs.close();
  } finally {
    server.closeAllConnections();
    await new Promise<void>((resolve) => server.close(() => resolve()));
    store.close();
    rmSync(tmpDir, { recursive: true, force: true });
  }
});

async function waitForCondition(
  predicate: () => boolean | Promise<boolean>,
  timeoutMs: number,
): Promise<void> {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (await predicate()) return;
    await new Promise((r) => setTimeout(r, 15));
  }
  throw new Error(`Timed out after ${timeoutMs}ms waiting for condition`);
}

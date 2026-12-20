import test from "node:test";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import http from "node:http";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";

import { materializePackageFile } from "@testlab/worker-common";

import {
  assertActiveWorktreeSessionSafe,
  formatSessionScopeHeader,
  seedControlRoomSession,
  SessionScopeTracker,
} from "../dist/session-seeder.js";
import {
  attestWebGlRenderer,
  awaitFiveGateReadiness,
  buildWebGlChromiumArgs,
  createPlaywrightDomReadinessProbe,
} from "../dist/readiness.js";
import { FullmagV2UiTargetObserverAdapter } from "../dist/fullmag-v2-observer.js";
import {
  buildPlaywrightConfigSource,
  collectPlaywrightOutputArtifactsAndGuardianVerdict,
  compressPlaywrightVideo,
  findPlaywrightFfmpegBinary,
  NeutralMockUiTargetObserverAdapter,
  PlaywrightUiExecutor,
  resolveUiVideoMode,
  selectUiTargetObserverAdapter,
  warmUpFrontendRoute,
} from "../dist/index.js";

function readRequestBody(req: http.IncomingMessage): Promise<string> {
  return new Promise((resolve, reject) => {
    const chunks: Buffer[] = [];
    req.on("data", (chunk: Buffer) => chunks.push(chunk));
    req.on("end", () => resolve(Buffer.concat(chunks).toString("utf8")));
    req.on("error", reject);
  });
}

test("formatSessionScopeHeader encodes 3-part session scope header canonically", () => {
  const header = formatSessionScopeHeader({
    session_id: "sess/alpha 1",
    session_epoch: "12",
    request_scope_epoch: "inst-9:12",
  });
  assert.equal(
    header,
    "session=sess%2Falpha%201&epoch=12&request_scope_epoch=inst-9%3A12",
  );
});

test("Active-Worktree Guard blocks replacing non-fmv user session without explicit consent and allows disposable fmv-* or explicit consent", async () => {
  let currentSession: Record<string, unknown> | null = {
    session_id: "user_1",
    name: "My Thesis Model",
    current: true,
  };
  const srv = http.createServer((req, res) => {
    if (req.method === "GET" && req.url === "/v2/sessions/current") {
      if (!currentSession) {
        res.writeHead(404).end();
        return;
      }
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify(currentSession));
      return;
    }
    if (req.method === "GET" && req.url === "/v2/sessions") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(
        JSON.stringify({
          schema_version: "2.0.0",
          sessions: currentSession ? [currentSession] : [],
        }),
      );
      return;
    }
    if (req.method === "DELETE" && req.url?.startsWith("/v2/sessions/")) {
      currentSession = null;
      res.writeHead(204).end();
      return;
    }
    res.writeHead(404).end();
  });
  await new Promise<void>((r) => srv.listen(0, "127.0.0.1", r));
  const addr = srv.address();
  const port = typeof addr === "object" && addr ? addr.port : 0;
  const apiBaseUrl = `http://127.0.0.1:${port}`;
  const pkg = mkdtempSync(path.join(tmpdir(), "fmv-guard-"));
  try {
    await assert.rejects(
      () =>
        seedControlRoomSession({
          apiBaseUrl,
          attemptId: "att_1",
          seed: { kind: "empty_workspace" },
          packageDir: pkg,
          isActiveUserWorktree: true,
        }),
      /ACTIVE_USER_SESSION_PROTECTED/,
    );

    // Disposable fmv-* session on active worktree is safe to replace without allowDisposableReplace.
    currentSession = {
      session_id: "sess_disposable",
      name: "fmv-att_prev",
      current: true,
    };
    await assertActiveWorktreeSessionSafe({
      apiBaseUrl,
      isActiveUserWorktree: true,
      allowDisposableReplace: false,
    });

    // Non-fmv session WITH explicit allowDisposableReplace: true is permitted.
    currentSession = {
      session_id: "user_2",
      name: "Important User Project",
      current: true,
    };
    const tracker = await seedControlRoomSession({
      apiBaseUrl,
      attemptId: "att_allow",
      seed: { kind: "empty_workspace" },
      packageDir: pkg,
      isActiveUserWorktree: true,
      allowDisposableReplace: true,
    });
    assert.equal(tracker.current(), null);
  } finally {
    rmSync(pkg, { recursive: true, force: true });
    srv.close();
  }
});

test("SessionScopeTracker starts at null on empty_workspace, tracks epoch switches across New/Open/Close Project, and resolves Fullmag v2 run (RF-2)", async () => {
  let activeSession: {
    session_id: string;
    session_epoch: string;
    request_scope_epoch: string;
    name: string;
    current: boolean;
  } | null = null;
  const deletedIds: string[] = [];
  const srv = http.createServer((req, res) => {
    if (req.method === "GET" && req.url === "/v2/sessions") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(
        JSON.stringify({
          schema_version: "2.0.0",
          sessions: activeSession
            ? [activeSession]
            : [{ session_id: "stale_0", current: true }],
        }),
      );
      return;
    }
    if (req.method === "DELETE" && req.url?.startsWith("/v2/sessions/")) {
      deletedIds.push(req.url.split("/").pop() ?? "");
      activeSession = null;
      res.writeHead(204).end();
      return;
    }
    if (req.method === "GET" && req.url === "/v2/sessions/current") {
      if (!activeSession) {
        res.writeHead(404).end();
        return;
      }
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify(activeSession));
      return;
    }
    if (req.method === "GET" && req.url === "/v2/sessions/current/status") {
      if (!activeSession) {
        res.writeHead(404).end();
        return;
      }
      res.writeHead(200, { "content-type": "application/json" });
      res.end(
        JSON.stringify({
          session: activeSession,
          run: { run_id: "run_99", status: "completed" },
        }),
      );
      return;
    }
    if (
      req.method === "GET" &&
      req.url === "/v2/sessions/current/simulation/runs/run_99"
    ) {
      if (!activeSession) {
        res.writeHead(404).end();
        return;
      }
      res.writeHead(200, { "content-type": "application/json" });
      res.end(
        JSON.stringify({
          session_id: activeSession.session_id,
          run_id: "run_99",
          status: "completed",
          execution_provenance: {
            execution_engine: "fem_cpu_mfem",
            precision: "double",
            resolved_execution: {
              backend: "fem",
              device: "cpu",
              precision: "double",
            },
          },
        }),
      );
      return;
    }
    if (req.url?.startsWith("/v2/sessions/current/diagnostics/")) {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(
        JSON.stringify({
          duration_ms: 412,
          ram_peak_bytes: 268435456,
          vram_peak_bytes: 0,
        }),
      );
      return;
    }
    res.writeHead(404).end();
  });
  await new Promise<void>((r) => srv.listen(0, "127.0.0.1", r));
  const addr = srv.address();
  const apiBaseUrl = `http://127.0.0.1:${typeof addr === "object" && addr ? addr.port : 0}`;
  const pkg = mkdtempSync(path.join(tmpdir(), "fmv-pkg-"));
  try {
    writeFileSync(path.join(pkg, "empty"), "");
    const tracker = await seedControlRoomSession({
      apiBaseUrl,
      attemptId: "att_2",
      seed: { kind: "empty_workspace" },
      packageDir: pkg,
      isActiveUserWorktree: false,
    });
    assert.deepEqual(deletedIds, ["stale_0"]);
    assert.equal(tracker.current(), null);
    assert.equal(tracker.lineage().length, 0);

    // Simulate UI test clicking "New Project" -> new session & epoch appear
    activeSession = {
      session_id: "sess_new",
      session_epoch: "5",
      request_scope_epoch: "instA:5",
      name: "Untitled",
      current: true,
    };
    const refreshed = await tracker.refreshFromStatus();
    assert.equal(refreshed?.session_id, "sess_new");
    assert.equal(tracker.lineage().length, 1);

    // Idempotent refresh on unchanged (session_id, session_epoch)
    await tracker.refreshFromStatus();
    assert.equal(tracker.lineage().length, 1);

    const observer = new FullmagV2UiTargetObserverAdapter({
      apiBaseUrl,
      scopeTracker: tracker,
    });
    const link = await observer.resolveSolverExecutionLink({
      attempt_id: "att_2",
      requested_profile: "fem_cpu",
      timeout_s: 30,
      ui_scope: "interface_and_solver",
      environment: { target_url: apiBaseUrl, target_key: "fullmag-control-room" },
    } as unknown as Parameters<FullmagV2UiTargetObserverAdapter["resolveSolverExecutionLink"]>[0]);
    assert.equal(link.targetExecutionId, "sess_new:run_99");
    assert.equal(link.status, "completed");
    assert.equal(link.resolvedSolverSpec?.discretization, "fem");
    assert.equal(link.resolvedSolverSpec?.device, "cpu");
    assert.equal(link.resolvedSolverSpec?.precision, "double");
    assert.equal(link.solverDurationMs, 412);
    assert.equal(link.telemetrySummary?.ram_peak_bytes, 268435456);
    assert.equal(link.telemetrySummary?.vram_peak_bytes, 0);

    // Simulate "Open Project" switching epoch, then "Close Project" returning 404
    activeSession = {
      session_id: "sess_opened",
      session_epoch: "6",
      request_scope_epoch: "instA:6",
      name: "Waveguide",
      current: true,
    };
    await tracker.refreshFromStatus();
    assert.equal(tracker.lineage().length, 2);

    activeSession = null;
    const afterClose = await tracker.refreshFromStatus();
    assert.equal(afterClose, null);
    assert.equal(tracker.current(), null);
    assert.equal(tracker.lineage().length, 2);
  } finally {
    rmSync(pkg, { recursive: true, force: true });
    srv.close();
  }
});

test("seedControlRoomSession supports python_script with SHA-256 consent, x-fullmag-session-scope, workspace_state_path, and blocks path traversal", async () => {
  const pkg = mkdtempSync(path.join(tmpdir(), "fmv-py-"));
  const scriptSource = "import fullmag as fm\nscene = fm.Scene(name='Waveguide')\n";
  const expectedSha = createHash("sha256").update(scriptSource, "utf8").digest("hex");

  const recordedRequests: Array<{
    method: string;
    url: string;
    scopeHeader: string | undefined;
    body: unknown;
  }> = [];

  const srv = http.createServer(async (req, res) => {
    const rawBody = await readRequestBody(req);
    const parsedBody = rawBody ? JSON.parse(rawBody) : null;
    recordedRequests.push({
      method: req.method ?? "GET",
      url: req.url ?? "",
      scopeHeader: req.headers["x-fullmag-session-scope"] as string | undefined,
      body: parsedBody,
    });

    if (req.method === "POST" && req.url === "/v2/sessions") {
      res.writeHead(201, { "content-type": "application/json" });
      res.end(JSON.stringify({ session_id: "sess_py_1", name: "fmv-att_py" }));
      return;
    }
    if (req.method === "GET" && req.url === "/v2/sessions/current/status") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(
        JSON.stringify({
          session: {
            session_id: "sess_py_1",
            session_epoch: "3",
            request_scope_epoch: "api1:3",
          },
        }),
      );
      return;
    }
    if (req.method === "GET" && req.url === "/v2/sessions/current") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(
        JSON.stringify({
          session_id: "sess_py_1",
          name: "fmv-att_py",
          current: true,
          script: {
            script_binding_id: "bind_1",
            binding_revision: 7,
          },
        }),
      );
      return;
    }
    if (req.method === "POST" && req.url === "/v2/sessions/current/model/script/apply") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify({ scene_revision: 2, script_revision: 1 }));
      return;
    }
    if (req.method === "GET" && req.url === "/v2/sessions/current/model/readiness") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify({ status: "ready" }));
      return;
    }
    if (
      req.url === "/v2/sessions/current/workspace/layout" ||
      req.url === "/v2/sessions/current/workspace/ribbon" ||
      req.url === "/v2/sessions/current/workspace/selection" ||
      req.url === "/v2/sessions/current/visualization/state"
    ) {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify({ ok: true }));
      return;
    }
    res.writeHead(404).end();
  });

  await new Promise<void>((r) => srv.listen(0, "127.0.0.1", r));
  const addr = srv.address();
  const apiBaseUrl = `http://127.0.0.1:${typeof addr === "object" && addr ? addr.port : 0}`;
  try {
    // Path traversal outside packageDir must fail-closed before touching network
    await assert.rejects(
      () =>
        seedControlRoomSession({
          apiBaseUrl,
          attemptId: "att_py",
          seed: { kind: "python_script", script_path: "../escape.py" },
          packageDir: pkg,
          isActiveUserWorktree: false,
        }),
      /escapes|traversal|Invalid/i,
    );

    writeFileSync(path.join(pkg, "seed.py"), scriptSource, "utf8");
    writeFileSync(
      path.join(pkg, "seed.workspace.json"),
      JSON.stringify({
        layout: { preset: "authoring" },
        ribbon: { active_tab: "simulation" },
        selection: { selected_ids: ["obj_1"] },
        visualization: { field: "magnetization" },
      }),
      "utf8",
    );

    const tracker = await seedControlRoomSession({
      apiBaseUrl,
      attemptId: "att_py",
      seed: {
        kind: "python_script",
        script_path: "seed.py",
        workspace_state_path: "seed.workspace.json",
      },
      packageDir: pkg,
      isActiveUserWorktree: false,
      laneSpec: {
        engine: "fullmag",
        discretization: "fem",
        device: "cpu",
        precision: "double",
      },
    });

    assert.deepEqual(tracker.current(), {
      session_id: "sess_py_1",
      session_epoch: "3",
      request_scope_epoch: "api1:3",
    });

    const createReq = recordedRequests.find(
      (r) => r.method === "POST" && r.url === "/v2/sessions",
    );
    assert.ok(createReq);
    assert.deepEqual(createReq.body, {
      name: "fmv-att_py",
      backend: "fem",
      device: "cpu",
      precision: "double",
      replace_current: true,
    });

    const applyReq = recordedRequests.find(
      (r) => r.method === "POST" && r.url === "/v2/sessions/current/model/script/apply",
    );
    assert.ok(applyReq);
    assert.equal(
      applyReq.scopeHeader,
      "session=sess_py_1&epoch=3&request_scope_epoch=api1%3A3",
    );
    const applyBody = applyReq.body as {
      source: string;
      consent: {
        executed_by_user: boolean;
        script_sha256: string;
        script_binding_id: string;
        binding_revision: number;
      };
    };
    assert.equal(applyBody.source, scriptSource);
    assert.equal(applyBody.consent.executed_by_user, true);
    assert.equal(applyBody.consent.script_sha256, expectedSha);
    assert.equal(applyBody.consent.script_binding_id, "bind_1");
    assert.equal(applyBody.consent.binding_revision, 7);

    const layoutReq = recordedRequests.find(
      (r) => r.method === "PUT" && r.url === "/v2/sessions/current/workspace/layout",
    );
    assert.ok(layoutReq);
    assert.equal(
      layoutReq.scopeHeader,
      "session=sess_py_1&epoch=3&request_scope_epoch=api1%3A3",
    );
  } finally {
    rmSync(pkg, { recursive: true, force: true });
    srv.close();
  }
});

test("seedControlRoomSession supports fms_archive with both raw binary .fms and base64:... package materialization (Ruling P3-R5)", async () => {
  const pkg = mkdtempSync(path.join(tmpdir(), "fmv-fms-"));
  const rawArchiveBytes = Buffer.from([0x50, 0x4b, 0x03, 0x04, 0xff, 0x00, 0x42, 0x99]);
  const expectedBase64 = rawArchiveBytes.toString("base64");
  const importsReceived: Array<{ fms_base64: string; restore_mode: string }> = [];

  const srv = http.createServer(async (req, res) => {
    const rawBody = await readRequestBody(req);
    if (req.method === "POST" && req.url === "/v2/sessions") {
      res.writeHead(201, { "content-type": "application/json" });
      res.end(JSON.stringify({ session_id: "sess_fms_1", name: "fmv-att_fms" }));
      return;
    }
    if (req.method === "GET" && req.url === "/v2/sessions/current/status") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(
        JSON.stringify({
          session: {
            session_id: "sess_fms_1",
            session_epoch: "9",
            request_scope_epoch: "api2:9",
          },
        }),
      );
      return;
    }
    if (req.method === "POST" && req.url === "/v2/sessions/current/persistence/imports") {
      importsReceived.push(JSON.parse(rawBody) as { fms_base64: string; restore_mode: string });
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify({ imported: true }));
      return;
    }
    res.writeHead(404).end();
  });

  await new Promise<void>((r) => srv.listen(0, "127.0.0.1", r));
  const addr = srv.address();
  const apiBaseUrl = `http://127.0.0.1:${typeof addr === "object" && addr ? addr.port : 0}`;
  try {
    // 1. Worker package materializer decodes "base64:..." for .fms into binary Buffer on disk
    const materializedPath = materializePackageFile(
      pkg,
      "fixtures/materialized.fms",
      `base64:${expectedBase64}`,
    );
    assert.deepEqual(readFileSync(materializedPath), rawArchiveBytes);

    await seedControlRoomSession({
      apiBaseUrl,
      attemptId: "att_fms_bin",
      seed: {
        kind: "fms_archive",
        archive_path: "fixtures/materialized.fms",
      },
      packageDir: pkg,
      isActiveUserWorktree: false,
    });

    // 2. Direct UTF-8 "base64:..." file on disk also works via session-seeder fallback
    writeFileSync(
      path.join(pkg, "fixtures", "inline-b64.fms"),
      `base64:${expectedBase64}`,
      "utf8",
    );
    await seedControlRoomSession({
      apiBaseUrl,
      attemptId: "att_fms_b64",
      seed: {
        kind: "fms_archive",
        archive_path: "fixtures/inline-b64.fms",
        restore_mode: "resume",
      },
      packageDir: pkg,
      isActiveUserWorktree: false,
    });

    assert.deepEqual(importsReceived, [
      { fms_base64: expectedBase64, restore_mode: "replace_project" },
      { fms_base64: expectedBase64, restore_mode: "resume" },
    ]);
  } finally {
    rmSync(pkg, { recursive: true, force: true });
    srv.close();
  }
});

test("buildWebGlChromiumArgs and attestWebGlRenderer enforce dual-WebGL swiftshader vs nvidia_egl fail-closed without silent fallback", () => {
  const swiftArgs = buildWebGlChromiumArgs("swiftshader");
  assert.ok(swiftArgs.includes("--use-angle=swiftshader-webgl"));
  assert.ok(swiftArgs.includes("--ignore-gpu-blocklist"));

  const nvidiaArgs = buildWebGlChromiumArgs("nvidia_egl");
  assert.ok(nvidiaArgs.includes("--use-angle=gl-egl"));
  assert.ok(nvidiaArgs.includes("--ignore-gpu-blocklist"));
  assert.ok(!nvidiaArgs.includes("--use-angle=swiftshader-webgl"));

  // Valid SwiftShader attestation
  attestWebGlRenderer(
    "swiftshader",
    "ANGLE (Google, Vulkan 1.3.0 (SwiftShader Device (Subzero) (0x0000C0DE)), SwiftShader driver)",
  );

  // Valid NVIDIA EGL attestation
  attestWebGlRenderer(
    "nvidia_egl",
    "ANGLE (NVIDIA, NVIDIA RTX A5000/PCIe/SSE2, OpenGL 4.6.0 NVIDIA 550.90.07)",
    "RTX A5000",
  );

  // Silent fallback to SwiftShader or llvmpipe under nvidia_egl MUST throw WEBGL_NVIDIA_EGL_FALLBACK_FORBIDDEN
  assert.throws(
    () =>
      attestWebGlRenderer(
        "nvidia_egl",
        "ANGLE (Google, Vulkan 1.3.0 (SwiftShader Device), SwiftShader driver)",
      ),
    /WEBGL_NVIDIA_EGL_FALLBACK_FORBIDDEN/,
  );
  assert.throws(
    () =>
      attestWebGlRenderer(
        "nvidia_egl",
        "Mesa/X.org llvmpipe (LLVM 17.0.6, 256 bits)",
      ),
    /WEBGL_NVIDIA_EGL_FALLBACK_FORBIDDEN/,
  );
  assert.throws(
    () => attestWebGlRenderer("nvidia_egl", "Intel(R) UHD Graphics 770"),
    /WEBGL_NVIDIA_EGL_FALLBACK_FORBIDDEN/,
  );
});

test("awaitFiveGateReadiness verifies 5 gates and fails closed on BINARY_COMMIT_MISMATCH or fallback WebGL renderer", async () => {
  let reportedCommit = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
  const srv = http.createServer((req, res) => {
    if (req.url === "/v2/platform/health" || req.url === "/v2/health") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify({ status: "ok", api_contract_version: "2.0.0" }));
      return;
    }
    if (req.url === "/v2/platform/openapi.json") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(
        JSON.stringify({
          openapi: "3.1.0",
          info: {
            title: "Fullmag API",
            version: "2.0.0",
            "x-fullmag-build-identity": {
              git_commit: reportedCommit,
              worktree_state: "clean",
            },
          },
        }),
      );
      return;
    }
    if (req.url === "/v2/sessions/current/status") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(
        JSON.stringify({
          session: {
            session_id: "sess_ready",
            session_epoch: "1",
            request_scope_epoch: "instR:1",
          },
        }),
      );
      return;
    }
    if (req.url === "/v2/sessions/current/model/readiness") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify({ status: "ready" }));
      return;
    }
    res.writeHead(404).end();
  });

  await new Promise<void>((r) => srv.listen(0, "127.0.0.1", r));
  const addr = srv.address();
  const apiBaseUrl = `http://127.0.0.1:${typeof addr === "object" && addr ? addr.port : 0}`;

  let rafTicks = 0;
  const fakeProbe = {
    async checkWorkspaceShellMounted(): Promise<boolean> {
      return true;
    },
    async readWebGlHealth() {
      return {
        hasContext: true,
        isContextLost: false,
        renderer: "ANGLE (NVIDIA, NVIDIA GeForce RTX 4090, OpenGL 4.6)",
        drawingBuffer: [1440, 900] as [number, number],
      };
    },
    async waitTwoAnimationFrames(): Promise<void> {
      rafTicks += 2;
    },
    getStartupFatalErrors(): readonly string[] {
      return [];
    },
  };

  try {
    const tracker = new SessionScopeTracker(apiBaseUrl);

    // Gate 1 fail-closed on commit mismatch
    await assert.rejects(
      () =>
        awaitFiveGateReadiness({
          apiBaseUrl,
          scopeTracker: tracker,
          webglProfile: "nvidia_egl",
          requestedCommitSha: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
          domProbe: fakeProbe,
        }),
      /BINARY_COMMIT_MISMATCH/,
    );

    // Matching commit passes all 5 gates
    const result = await awaitFiveGateReadiness({
      apiBaseUrl,
      scopeTracker: tracker,
      webglProfile: "nvidia_egl",
      requestedCommitSha: reportedCommit,
      domProbe: fakeProbe,
    });
    assert.equal(result.gitCommit, reportedCommit);
    assert.equal(result.sessionScope?.session_id, "sess_ready");
    assert.equal(rafTicks, 2);
  } finally {
    srv.close();
  }
});

test("selectUiTargetObserverAdapter routes fullmag-* to FullmagV2UiTargetObserverAdapter, preserves neutral-ui-app, and configures retain-on-failure trace", () => {
  const fullmagObserver = selectUiTargetObserverAdapter({
    targetKey: "fullmag-control-room",
    apiBaseUrl: "http://127.0.0.1:8081",
  });
  assert.ok(fullmagObserver instanceof FullmagV2UiTargetObserverAdapter);

  const neutralObserver = selectUiTargetObserverAdapter({
    targetKey: "neutral-ui-app",
    apiBaseUrl: "http://127.0.0.1:8080",
  });
  assert.ok(neutralObserver instanceof NeutralMockUiTargetObserverAdapter);

  const cfgSource = buildPlaywrightConfigSource({
    packageDir: "/tmp/pkg",
    timeoutMs: 30000,
    pwOutputDir: "/tmp/out",
    pwReportPath: "/tmp/report.json",
    liveReporterPath: "/tmp/reporter.mjs",
    browserBaseUrl: "http://127.0.0.1:8080",
    webglProfile: "swiftshader",
  });
  assert.match(cfgSource, /trace:\s*"retain-on-failure"/);
  assert.match(cfgSource, /--use-angle=swiftshader-webgl/);
});

test("FullmagV2UiTargetObserverAdapter synthesizes GPU telemetry from real OpenAPI v2 schemas and recovers from 409 stale session scope", async () => {
  const freshScope = "session=sess_gpu&epoch=11&request_scope_epoch=instG%3A11";
  let sawStale409 = false;
  const srv = http.createServer((req, res) => {
    const scopeHdr = req.headers["x-fullmag-session-scope"];
    if (req.url === "/v2/sessions/current/status") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(
        JSON.stringify({
          session: {
            session_id: "sess_gpu",
            session_epoch: "11",
            request_scope_epoch: "instG:11",
          },
          run: { run_id: "run_gpu_7", status: "completed" },
        }),
      );
      return;
    }
    if (scopeHdr && scopeHdr !== freshScope) {
      sawStale409 = true;
      res.writeHead(409, { "content-type": "application/json" });
      res.end(JSON.stringify({ code: "request_context_stale" }));
      return;
    }
    if (req.url === "/v2/sessions/current/simulation/runs/run_gpu_7") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(
        JSON.stringify({
          session_id: "sess_gpu",
          run_id: "run_gpu_7",
          status: "completed",
          requested_backend: "fdm",
          requested_device: "gpu",
          requested_precision: "single",
          resolved_backend: "fdm",
          resolved_device: "gpu",
          resolved_precision: "single",
          solver_time_seconds: 0.75,
        }),
      );
      return;
    }
    if (req.url === "/v2/sessions/current/diagnostics/performance") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(
        JSON.stringify({
          elapsed_monotonic_ns: 750_000_000,
          points: [
            {
              elapsed_monotonic_ns: 350_000_000,
              rss_bytes: 300_000_000,
              gpu_memory_bytes: 512_000_000,
              cpu_percent: 120,
              gpu_percent: 82,
            },
            {
              elapsed_monotonic_ns: 750_000_000,
              rss_bytes: 340_000_000,
              gpu_memory_bytes: 640_000_000,
              cpu_percent: 140,
              gpu_percent: 90,
            },
          ],
        }),
      );
      return;
    }
    if (req.url === "/v2/sessions/current/diagnostics/gpu") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(
        JSON.stringify({
          status: "ok",
          sample_time_unix_ms: Date.now(),
          devices: [
            {
              index: 0,
              uuid: "GPU-aaaa-bbbb",
              name: "NVIDIA RTX A5000",
              memory_used_mb: 610,
              memory_total_mb: 24576,
              utilization_gpu_percent: 88,
            },
          ],
        }),
      );
      return;
    }
    if (req.url === "/v2/sessions/current/diagnostics/cpu") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(
        JSON.stringify({
          status: "ok",
          process_rss_mb: 320,
          process_cpu_percent: 130,
          utilization_cpu_percent: 45,
        }),
      );
      return;
    }
    res.writeHead(404).end();
  });

  await new Promise<void>((r) => srv.listen(0, "127.0.0.1", r));
  const addr = srv.address();
  const apiBaseUrl = `http://127.0.0.1:${typeof addr === "object" && addr ? addr.port : 0}`;
  try {
    // Seed tracker with an intentionally stale pin to verify automatic refresh + 409 resilience
    const staleTracker = new SessionScopeTracker(apiBaseUrl, {
      session_id: "sess_gpu",
      session_epoch: "10",
      request_scope_epoch: "instG:10",
    });
    const observer = new FullmagV2UiTargetObserverAdapter({
      apiBaseUrl,
      scopeTracker: staleTracker,
    });
    const linked = await observer.resolveSolverExecutionLink({
      attempt_id: "att_gpu",
      requested_profile: "fdm_gpu",
      timeout_s: 20,
      ui_scope: "interface_and_solver",
      environment: { target_url: apiBaseUrl, target_key: "fullmag-control-room" },
    } as unknown as Parameters<FullmagV2UiTargetObserverAdapter["resolveSolverExecutionLink"]>[0]);

    assert.equal(sawStale409, false); // refreshed proactively before scoped calls!
    assert.equal(linked.targetExecutionId, "sess_gpu:run_gpu_7");
    assert.equal(linked.resolvedLane, "fdm_gpu");
    assert.equal(linked.resolvedSolverSpec?.discretization, "fdm");
    assert.equal(linked.resolvedSolverSpec?.device, "gpu");
    assert.equal(linked.resolvedSolverSpec?.precision, "single");
    assert.equal(linked.confirmedGpuUuid, "GPU-aaaa-bbbb");
    assert.equal(linked.confirmedGpuModel, "NVIDIA RTX A5000");
    assert.equal(linked.solverDurationMs, 750);
    assert.equal(linked.telemetrySummary?.telemetry_complete, true);
    assert.equal(linked.telemetrySummary?.ram_peak_bytes, 340_000_000);
    assert.equal(linked.telemetrySummary?.vram_peak_bytes, 640_000_000);
    assert.equal(staleTracker.lineage().length, 2);
  } finally {
    srv.close();
  }
});

test("Fix Round 1: python_script reads R3 binding from GET /v2/sessions/current/model/script (when /current has script:null) and sends gpu_selection.selector='required'", async () => {
  const pkg = mkdtempSync(path.join(tmpdir(), "fmv-r1-py-"));
  const scriptSource = "import fullmag as fm\nscene = fm.Scene(name='R1')\n";
  writeFileSync(path.join(pkg, "seed.py"), scriptSource, "utf8");

  let capturedCreateBody: Record<string, unknown> | null = null;
  let capturedApplyBody: {
    source: string;
    consent: {
      executed_by_user: boolean;
      script_sha256: string;
      script_binding_id: string;
      binding_revision: number;
    };
  } | null = null;
  let modelScriptScopeHeader: string | undefined;

  const srv = http.createServer(async (req, res) => {
    const rawBody = await readRequestBody(req);
    if (req.method === "POST" && req.url === "/v2/sessions") {
      capturedCreateBody = JSON.parse(rawBody) as Record<string, unknown>;
      res.writeHead(201, { "content-type": "application/json" });
      res.end(JSON.stringify({ session_id: "sess_r1", name: "fmv-att_r1" }));
      return;
    }
    if (req.method === "GET" && req.url === "/v2/sessions/current/status") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(
        JSON.stringify({
          session: {
            session_id: "sess_r1",
            session_epoch: "1",
            request_scope_epoch: "apiR1:1",
          },
        }),
      );
      return;
    }
    if (req.method === "GET" && req.url === "/v2/sessions/current") {
      // Real fullmag-api returns script: null on a freshly created scratch session
      res.writeHead(200, { "content-type": "application/json" });
      res.end(
        JSON.stringify({
          schema_version: "2.0.0",
          session_id: "sess_r1",
          name: "fmv-att_r1",
          script: null,
          current: true,
        }),
      );
      return;
    }
    if (req.method === "GET" && req.url === "/v2/sessions/current/model/script") {
      modelScriptScopeHeader = req.headers["x-fullmag-session-scope"] as string | undefined;
      res.writeHead(200, { "content-type": "application/json" });
      res.end(
        JSON.stringify({
          script_path: "",
          source: "",
          bytes: 0,
          origin: "none",
          script_binding_id: "bind-0123456789abcdef01234567",
          binding_revision: 1,
        }),
      );
      return;
    }
    if (req.method === "POST" && req.url === "/v2/sessions/current/model/script/apply") {
      capturedApplyBody = JSON.parse(rawBody) as typeof capturedApplyBody;
      if (
        capturedApplyBody?.consent.script_binding_id !== "bind-0123456789abcdef01234567" ||
        capturedApplyBody?.consent.binding_revision !== 1
      ) {
        res.writeHead(409, { "content-type": "application/json" });
        res.end(JSON.stringify({ code: "script_binding_changed" }));
        return;
      }
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify({ scene_revision: 1, script_revision: 1 }));
      return;
    }
    res.writeHead(404).end();
  });

  await new Promise<void>((r) => srv.listen(0, "127.0.0.1", r));
  const addr = srv.address();
  const apiBaseUrl = `http://127.0.0.1:${typeof addr === "object" && addr ? addr.port : 0}`;
  try {
    await seedControlRoomSession({
      apiBaseUrl,
      attemptId: "att_r1",
      seed: { kind: "python_script", script_path: "seed.py" },
      packageDir: pkg,
      isActiveUserWorktree: false,
      laneSpec: {
        engine: "fullmag",
        discretization: "fem",
        device: "gpu",
        precision: "double",
      },
      allocatedGpuUuid: "GPU-11112222-3333-4444-5555-666677778888",
    });

    assert.equal(
      modelScriptScopeHeader,
      "session=sess_r1&epoch=1&request_scope_epoch=apiR1%3A1",
    );
    assert.deepEqual(capturedCreateBody?.gpu_selection, {
      selector: "required",
      device_uuids: ["GPU-11112222-3333-4444-5555-666677778888"],
    });
    assert.equal(
      capturedApplyBody?.consent.script_binding_id,
      "bind-0123456789abcdef01234567",
    );
    assert.equal(capturedApplyBody?.consent.binding_revision, 1);
  } finally {
    rmSync(pkg, { recursive: true, force: true });
    srv.close();
  }
});

test("Fix Round 1: root-level x-fullmag-build-identity in /v2/platform/openapi.json, empty_workspace multi-slot non-current user session guard, and 3D canvas selector priority", async () => {
  const rootCommit = "1234567890abcdef1234567890abcdef12345678";
  const deletedSessionIds: string[] = [];
  const srv = http.createServer((req, res) => {
    if (req.url === "/v2/platform/health") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify({ status: "ok" }));
      return;
    }
    if (req.url === "/v2/platform/openapi.json") {
      // Real fullmag-api places x-fullmag-build-identity at document root (openapi_v2.rs:1504)
      res.writeHead(200, { "content-type": "application/json" });
      res.end(
        JSON.stringify({
          openapi: "3.1.0",
          info: { title: "Fullmag API", version: "2.0.0" },
          "x-fullmag-build-identity": {
            built_at_utc: "2026-12-13T14:00:00Z",
            git_commit: rootCommit,
            worktree_state: "clean",
            source_snapshot_sha256: null,
          },
        }),
      );
      return;
    }
    if (req.method === "GET" && req.url === "/v2/sessions/current") {
      // Current session is disposable fmv-*, while a second background slot holds user work
      res.writeHead(200, { "content-type": "application/json" });
      res.end(
        JSON.stringify({
          session_id: "sess_disp",
          name: "fmv-old",
          current: true,
        }),
      );
      return;
    }
    if (req.method === "GET" && req.url === "/v2/sessions/current/status") {
      res.writeHead(404).end();
      return;
    }
    if (req.method === "GET" && req.url === "/v2/sessions") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(
        JSON.stringify({
          schema_version: "2.0.0",
          sessions: [
            { session_id: "sess_disp", name: "fmv-old", current: true },
            { session_id: "sess_bg_user", name: "User Slot 2 Research", current: false },
          ],
        }),
      );
      return;
    }
    if (req.method === "DELETE" && req.url?.startsWith("/v2/sessions/")) {
      deletedSessionIds.push(req.url.split("/").pop() ?? "");
      res.writeHead(204).end();
      return;
    }
    res.writeHead(404).end();
  });

  await new Promise<void>((r) => srv.listen(0, "127.0.0.1", r));
  const addr = srv.address();
  const apiBaseUrl = `http://127.0.0.1:${typeof addr === "object" && addr ? addr.port : 0}`;
  const pkg = mkdtempSync(path.join(tmpdir(), "fmv-r1-root-"));
  try {
    const tracker = new SessionScopeTracker(apiBaseUrl);
    const readiness = await awaitFiveGateReadiness({
      apiBaseUrl,
      scopeTracker: tracker,
      webglProfile: "swiftshader",
      requestedCommitSha: rootCommit,
      expectNoSession: true,
    });
    assert.equal(readiness.gitCommit, rootCommit);

    const observer = new FullmagV2UiTargetObserverAdapter({ apiBaseUrl });
    const version = await observer.readApplicationVersion(apiBaseUrl);
    assert.equal(version, `fullmag@${rootCommit.slice(0, 12)}`);

    // Non-current user session in multi-slot /v2/sessions must block empty_workspace without deleting anything!
    await assert.rejects(
      () =>
        seedControlRoomSession({
          apiBaseUrl,
          attemptId: "att_multi",
          seed: { kind: "empty_workspace" },
          packageDir: pkg,
          isActiveUserWorktree: true,
          allowDisposableReplace: false,
        }),
      /ACTIVE_USER_SESSION_PROTECTED/,
    );
    assert.deepEqual(deletedSessionIds, []);

    // Playwright DOM probe prefers [data-testid="viewport-3d"] canvas over an earlier 2D ECharts canvas
    const queriedSelectors: string[] = [];
    const fakePage = {
      async evaluate<R>(fn: () => R): Promise<R> {
        const prevDoc = (globalThis as Record<string, unknown>).document;
        (globalThis as Record<string, unknown>).document = {
          querySelector(sel: string) {
            queriedSelectors.push(sel);
            if (sel === '[data-testid="viewport-3d"] canvas') {
              return {
                getContext(kind: string) {
                  if (kind !== "webgl2") return null;
                  return {
                    RENDERER: 0x1f01,
                    drawingBufferWidth: 1440,
                    drawingBufferHeight: 900,
                    isContextLost: () => false,
                    getExtension: () => ({ UNMASKED_RENDERER_WEBGL: 0x9246 }),
                    getParameter: () => "ANGLE (Google, SwiftShader Device)",
                  };
                },
              };
            }
            // Earlier 2D ECharts canvas returns null for webgl2!
            return {
              getContext: () => null,
            };
          },
        };
        try {
          return await fn();
        } finally {
          (globalThis as Record<string, unknown>).document = prevDoc;
        }
      },
    };
    const domProbe = createPlaywrightDomReadinessProbe(fakePage);
    const glHealth = await domProbe.readWebGlHealth();
    assert.equal(glHealth?.hasContext, true);
    assert.equal(glHealth?.renderer, "ANGLE (Google, SwiftShader Device)");
    assert.equal(queriedSelectors[0], '[data-testid="viewport-3d"] canvas');
  } finally {
    rmSync(pkg, { recursive: true, force: true });
    srv.close();
  }
});

test("Fix Round 1: FullmagV2UiTargetObserverAdapter ignores pre-existing Stage 0 baselineRunIds, keeps CPU runs free of GPU 0 pollution, and attributes multi-GPU runs via LiveStatus", async () => {
  let currentRunId = "run_stage0_seeded";
  let currentDevice: "cpu" | "gpu" = "cpu";

  const srv = http.createServer((req, res) => {
    if (req.url === "/v2/sessions/current") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify({ session_id: "sess_host", current: true }));
      return;
    }
    if (req.url === "/v2/sessions/current/status") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(
        JSON.stringify({
          session: {
            session_id: "sess_host",
            session_epoch: "2",
            request_scope_epoch: "instM:2",
          },
          run: {
            run_id: currentRunId,
            status: "completed",
            ...(currentDevice === "gpu"
              ? {
                  resolved_gpu_uuid: "GPU-card-1",
                  resolved_gpu_name: "NVIDIA RTX A6000",
                }
              : {}),
          },
          ...(currentDevice === "gpu"
            ? {
                gpu_reservation: {
                  allocation_mode: "exclusive",
                  gpu_uuid: "GPU-card-1",
                  gpu_name: "NVIDIA RTX A6000",
                },
              }
            : {}),
        }),
      );
      return;
    }
    if (
      req.url === "/v2/sessions/current/simulation/runs/current" ||
      req.url === `/v2/sessions/current/simulation/runs/${currentRunId}`
    ) {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(
        JSON.stringify({
          session_id: "sess_host",
          run_id: currentRunId,
          status: "completed",
          requested_backend: "fem",
          requested_device: currentDevice,
          requested_precision: "double",
          resolved_backend: "fem",
          resolved_device: currentDevice,
          resolved_precision: "double",
          solver_time_seconds: 0.5,
        }),
      );
      return;
    }
    if (req.url === "/v2/sessions/current/diagnostics/performance") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(
        JSON.stringify({
          elapsed_monotonic_ns: 500_000_000,
          points: [{ elapsed_monotonic_ns: 500_000_000, rss_bytes: 200_000_000 }],
        }),
      );
      return;
    }
    if (req.url === "/v2/sessions/current/diagnostics/gpu") {
      // Multi-GPU host always reports 2 physical GPUs with non-zero VRAM even during CPU runs!
      res.writeHead(200, { "content-type": "application/json" });
      res.end(
        JSON.stringify({
          status: "ok",
          sample_time_unix_ms: Date.now(),
          devices: [
            {
              index: 0,
              uuid: "GPU-card-0",
              name: "NVIDIA RTX 3090",
              memory_used_mb: 1024,
              memory_total_mb: 24576,
              utilization_gpu_percent: 12,
            },
            {
              index: 1,
              uuid: "GPU-card-1",
              name: "NVIDIA RTX A6000",
              memory_used_mb: 2048,
              memory_total_mb: 49152,
              utilization_gpu_percent: 91,
            },
          ],
        }),
      );
      return;
    }
    if (req.url === "/v2/sessions/current/diagnostics/cpu") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(
        JSON.stringify({
          status: "ok",
          process_rss_mb: 200,
          process_cpu_percent: 100,
          utilization_cpu_percent: 25,
        }),
      );
      return;
    }
    res.writeHead(404).end();
  });

  await new Promise<void>((r) => srv.listen(0, "127.0.0.1", r));
  const addr = srv.address();
  const apiBaseUrl = `http://127.0.0.1:${typeof addr === "object" && addr ? addr.port : 0}`;
  try {
    const tracker = new SessionScopeTracker(apiBaseUrl);
    const observer = new FullmagV2UiTargetObserverAdapter({
      apiBaseUrl,
      scopeTracker: tracker,
    });
    await observer.beforeScenario(apiBaseUrl);

    // 1. Pre-existing Stage 0 run_stage0_seeded must NOT be reported as newly executed
    const unstartedLink = await observer.resolveSolverExecutionLink({
      attempt_id: "att_base",
      requested_profile: "fem_cpu",
      timeout_s: 10,
      ui_scope: "interface_and_solver",
      environment: { target_url: apiBaseUrl, target_key: "fullmag-control-room" },
    } as unknown as Parameters<FullmagV2UiTargetObserverAdapter["resolveSolverExecutionLink"]>[0]);
    assert.equal(unstartedLink.targetExecutionId, null);
    assert.equal(unstartedLink.status, "not_found");

    // 2. New CPU run on a multi-GPU host must NOT inherit GPU-card-0 identity or VRAM
    currentRunId = "run_cpu_new";
    currentDevice = "cpu";
    const cpuLink = await observer.resolveSolverExecutionLink({
      attempt_id: "att_cpu",
      requested_profile: "fem_cpu",
      timeout_s: 10,
      ui_scope: "interface_and_solver",
      environment: { target_url: apiBaseUrl, target_key: "fullmag-control-room" },
    } as unknown as Parameters<FullmagV2UiTargetObserverAdapter["resolveSolverExecutionLink"]>[0]);
    assert.equal(cpuLink.targetExecutionId, "sess_host:run_cpu_new");
    assert.equal(cpuLink.confirmedGpuUuid, null);
    assert.equal(cpuLink.confirmedGpuModel, null);
    assert.equal(cpuLink.resolvedSolverSpec?.gpu_uuid, null);
    assert.equal(cpuLink.telemetrySummary?.vram_peak_bytes, 0);
    assert.equal(cpuLink.telemetrySummary?.gpu_device_id, null);

    // 3. New GPU run on multi-GPU host attributes GPU-card-1 (from LiveStatus), NOT devices[0]
    currentRunId = "run_gpu_card1";
    currentDevice = "gpu";
    const gpuLink = await observer.resolveSolverExecutionLink({
      attempt_id: "att_gpu1",
      requested_profile: "fem_gpu",
      timeout_s: 10,
      ui_scope: "interface_and_solver",
      allocated_gpu: { node_id: "node1", uuid: "GPU-card-1", model: "NVIDIA RTX A6000" },
      environment: { target_url: apiBaseUrl, target_key: "fullmag-control-room" },
    } as unknown as Parameters<FullmagV2UiTargetObserverAdapter["resolveSolverExecutionLink"]>[0]);
    assert.equal(gpuLink.targetExecutionId, "sess_host:run_gpu_card1");
    assert.equal(gpuLink.confirmedGpuUuid, "GPU-card-1");
    assert.equal(gpuLink.confirmedGpuModel, "NVIDIA RTX A6000");
    assert.equal(gpuLink.telemetrySummary?.vram_peak_bytes, 2048 * 1024 * 1024);
    assert.equal(gpuLink.telemetrySummary?.gpu_avg_util_pct, 91);
  } finally {
    srv.close();
  }
});

test("warmUpFrontendRoute warms slow /workspace compiles with progress, falls back on 404, retries transient 503, and fails fast on 403", async () => {
  let mode: "slow_workspace" | "fallback_home" | "transient_503" | "forbidden_403" = "slow_workspace";
  let workspaceHits = 0;
  let homeHits = 0;

  const srv = http.createServer((req, res) => {
    if (req.url === "/workspace") {
      workspaceHits += 1;
      if (mode === "slow_workspace") {
        setTimeout(() => {
          res.writeHead(200, { "content-type": "text/html" });
          res.end("<html><body>Control Room Workspace</body></html>");
        }, 70);
        return;
      }
      if (mode === "fallback_home") {
        res.writeHead(404).end("not found");
        return;
      }
      if (mode === "transient_503") {
        if (workspaceHits === 1) {
          res.writeHead(503).end("booting");
          return;
        }
        res.writeHead(200, { "content-type": "text/html" }).end("<html>ok</html>");
        return;
      }
      if (mode === "forbidden_403") {
        res.writeHead(403).end("forbidden");
        return;
      }
    }
    if (req.url === "/home") {
      homeHits += 1;
      res.writeHead(200, { "content-type": "text/html" }).end("<html>home</html>");
      return;
    }
    res.writeHead(404).end();
  });

  await new Promise<void>((resolve) => srv.listen(0, "127.0.0.1", resolve));
  const addr = srv.address();
  const baseUrl = `http://127.0.0.1:${typeof addr === "object" && addr ? addr.port : 0}`;
  try {
    // 1. Slow /workspace compile invokes onProgress and completes cleanly
    const progressCalls: Array<{ elapsedMs: number; route: string }> = [];
    const slowRes = await warmUpFrontendRoute(baseUrl, {
      timeoutMs: 2_000,
      progressIntervalMs: 25,
      onProgress: (elapsedMs, route) => progressCalls.push({ elapsedMs, route }),
    });
    assert.equal(slowRes.route, "/workspace");
    assert.equal(slowRes.status, 200);
    assert.equal(slowRes.attempts, 1);
    assert.ok(progressCalls.length >= 1 && progressCalls[0]?.route === "/workspace");

    // 2. 404 on /workspace falls back to /home
    mode = "fallback_home";
    workspaceHits = 0;
    homeHits = 0;
    const fallbackRes = await warmUpFrontendRoute(baseUrl, { timeoutMs: 2_000, progressIntervalMs: 0 });
    assert.equal(fallbackRes.route, "/home");
    assert.equal(fallbackRes.status, 200);
    assert.equal(workspaceHits, 1);
    assert.equal(homeHits, 1);

    // 3. Transient 503 retries and recovers
    mode = "transient_503";
    workspaceHits = 0;
    const retryRes = await warmUpFrontendRoute(baseUrl, {
      timeoutMs: 2_000,
      retryDelayMs: 20,
      progressIntervalMs: 0,
    });
    assert.equal(retryRes.route, "/workspace");
    assert.equal(retryRes.status, 200);
    assert.equal(workspaceHits, 2);

    // 4. Non-retryable 403 fails immediately in 1 attempt
    mode = "forbidden_403";
    workspaceHits = 0;
    await assert.rejects(
      () => warmUpFrontendRoute(baseUrl, { timeoutMs: 2_000, retryDelayMs: 20, progressIntervalMs: 0 }),
      /HTTP 403/,
    );
    assert.equal(workspaceHits, 1);

    // 5. Invalid or credentialed URL fails immediately without retrying
    const tBad = Date.now();
    await assert.rejects(
      () => warmUpFrontendRoute("http://user:pass@127.0.0.1:8080", { timeoutMs: 5_000, retryDelayMs: 200 }),
      /poświadczeń/,
    );
    await assert.rejects(
      () => warmUpFrontendRoute("ftp://127.0.0.1:8080", { timeoutMs: 5_000, retryDelayMs: 200 }),
      /HTTP\(S\)/,
    );
    assert.ok(Date.now() - tBad < 500);

    // 6. Slow trickling SSR response hits wall-clock TimeoutError / FRONTEND_WARMUP_TIMED_OUT
    const slowSrv = http.createServer((_req, res) => {
      res.writeHead(200, { "content-type": "text/html" });
      res.write("<html>");
      const trickle = setInterval(() => {
        if (!res.destroyed) res.write(" ");
      }, 15);
      res.once("close", () => clearInterval(trickle));
    });
    await new Promise<void>((resolve) => slowSrv.listen(0, "127.0.0.1", resolve));
    const slowAddr = slowSrv.address();
    const slowUrl = `http://127.0.0.1:${typeof slowAddr === "object" && slowAddr ? slowAddr.port : 0}`;
    try {
      await assert.rejects(
        () => warmUpFrontendRoute(slowUrl, { timeoutMs: 90, retryDelayMs: 20, progressIntervalMs: 0 }),
        (err: unknown) =>
          err instanceof Error &&
          err.name === "TimeoutError" &&
          (err as { code?: unknown }).code === "FRONTEND_WARMUP_TIMED_OUT",
      );
    } finally {
      slowSrv.closeAllConnections();
      slowSrv.close();
    }
  } finally {
    srv.close();
  }
});

test("buildPlaywrightConfigSource enables compressed 960x540 video recording by default and honors TESTLAB_UI_VIDEO_MODE", () => {
  assert.equal(resolveUiVideoMode({}), "on");
  assert.equal(resolveUiVideoMode({ TESTLAB_UI_VIDEO_MODE: "retain-on-failure" }), "retain-on-failure");
  assert.equal(resolveUiVideoMode({ TESTLAB_UI_VIDEO_MODE: "off" }), "off");
  assert.equal(resolveUiVideoMode({ TESTLAB_UI_VIDEO_MODE: "false" }), "off");

  const defaultCfg = buildPlaywrightConfigSource({
    packageDir: "/tmp/pkg",
    timeoutMs: 60_000,
    pwOutputDir: "/tmp/pw-out",
    pwReportPath: "/tmp/pw-report.json",
    liveReporterPath: "/tmp/live-reporter.mjs",
    browserBaseUrl: "http://127.0.0.1:8080",
    videoMode: "on",
  });
  assert.match(defaultCfg, /video:\s*\{\s*mode:\s*"on",\s*size:\s*\{\s*width:\s*960,\s*height:\s*540\s*\}\s*\}/);

  const offCfg = buildPlaywrightConfigSource({
    packageDir: "/tmp/pkg",
    timeoutMs: 60_000,
    pwOutputDir: "/tmp/pw-out",
    pwReportPath: "/tmp/pw-report.json",
    liveReporterPath: "/tmp/live-reporter.mjs",
    browserBaseUrl: "http://127.0.0.1:8080",
    videoMode: "off",
  });
  assert.match(offCfg, /video:\s*"off"/);
});

test("findPlaywrightFfmpegBinary locates newest ffmpeg-N binary across platforms and collectPlaywrightOutputArtifacts compresses and uploads recording.webm", async () => {
  const dir = mkdtempSync(path.join(tmpdir(), "testlab-video-compress-"));
  const browsersDir = path.join(dir, "ms-playwright");
  const winAppDataDir = path.join(dir, "win-localappdata");
  const pwOutputDir = path.join(dir, "pw-out");
  const testRunDir = path.join(pwOutputDir, "scenario-chromium");
  mkdirSync(path.join(browsersDir, "ffmpeg-1010"), { recursive: true });
  mkdirSync(path.join(browsersDir, "ffmpeg-1013"), { recursive: true });
  mkdirSync(path.join(winAppDataDir, "ms-playwright", "ffmpeg-1013"), { recursive: true });
  mkdirSync(testRunDir, { recursive: true });

  const oldBin = path.join(browsersDir, "ffmpeg-1010", "ffmpeg-linux");
  const newBin = path.join(browsersDir, "ffmpeg-1013", "ffmpeg-linux");
  const winBin = path.join(winAppDataDir, "ms-playwright", "ffmpeg-1013", "ffmpeg-win64.exe");
  writeFileSync(winBin, "stub", "utf8");
  writeFileSync(oldBin, "#!/bin/sh\nexit 1\n", "utf8");
  // Fake ffmpeg script: verifies VP9 screen flags + default -r 8 even with blank env, writes compact payload
  const fakeFfmpegScript = [
    "#!/bin/sh",
    'case "$*" in',
    '  *"-r 8"*"-c:v libvpx-vp9"*"-tune-content screen"*) ;;',
    '  *) echo "missing vp9 screen or default fps flags: $*" >&2; exit 2 ;;',
    "esac",
    'out=""',
    'for arg in "$@"; do out="$arg"; done',
    'printf "VP9_COMPACT_WEBM_DATA" > "$out"',
    "exit 0",
  ].join("\n");
  writeFileSync(newBin, fakeFfmpegScript, "utf8");
  const slowBin = path.join(dir, "slow-ffmpeg.sh");
  writeFileSync(slowBin, "#!/bin/sh\nsleep 10\n", "utf8");
  if (process.platform !== "win32") {
    chmodSync(oldBin, 0o755);
    chmodSync(newBin, 0o755);
    chmodSync(slowBin, 0o755);
  }

  const rawVideoPath = path.join(testRunDir, "video.webm");
  writeFileSync(rawVideoPath, Buffer.alloc(64 * 1024, 0x41));
  const rawSecondPath = path.join(testRunDir, "video-2.webm");
  writeFileSync(rawSecondPath, Buffer.alloc(48 * 1024, 0x42));

  try {
    const foundLinux = findPlaywrightFfmpegBinary({ PLAYWRIGHT_BROWSERS_PATH: browsersDir }, [], "linux");
    assert.equal(foundLinux, newBin);
    const foundWin = findPlaywrightFfmpegBinary({ LOCALAPPDATA: winAppDataDir }, [], "win32");
    assert.equal(foundWin, winBin);

    const uploads: Array<{ relPath: string; contentType?: string; bytes: number; body: string }> = [];
    const logs: string[] = [];

    const prevMaxBytesEnv = process.env.TESTLAB_UI_VIDEO_MAX_BYTES;
    const prevFpsEnv = process.env.TESTLAB_UI_VIDEO_FPS;
    // Empty/whitespace env vars must NOT clamp to minimum (e.g. fps=2 or max=1 MiB)
    process.env.TESTLAB_UI_VIDEO_MAX_BYTES = "   ";
    process.env.TESTLAB_UI_VIDEO_FPS = "   ";
    try {
      const outcome = await collectPlaywrightOutputArtifactsAndGuardianVerdict({
        pwOutputDir,
        pwReportPath: path.join(dir, "missing-report.json"),
        exitCode: 0,
        ffmpegBin: process.platform === "win32" ? null : newBin,
        minBytesToCompress: 1024,
        uploadFile: async (relPath, filePath, contentType) => {
          const buf = readFileSync(filePath);
          uploads.push({ relPath, contentType, bytes: buf.length, body: buf.toString("utf8") });
          return {
            artifact_id: `art_${uploads.length}`,
            attempt_id: "att_vid",
            relative_path: relPath,
            producer: "observer",
            content_type: contentType ?? "application/octet-stream",
            size_bytes: buf.length,
            sha256: "a".repeat(64),
            created_at: new Date().toISOString(),
          };
        },
        uploadArtifact: async () => ({}) as never,
        appendLog: (_stage, line) => logs.push(line),
      });

      assert.equal(outcome.videoArtifactPath, "recording.webm");
      assert.equal(uploads.length, 2);
      assert.equal(uploads[0]?.relPath, "recording.webm");
      assert.equal(uploads[0]?.contentType, "video/webm");
      assert.equal(uploads[1]?.relPath, "recordings/recording-2.webm");
      assert.equal(uploads[1]?.contentType, "video/webm");
      if (process.platform !== "win32") {
        assert.equal(uploads[0]?.body, "VP9_COMPACT_WEBM_DATA");
        assert.ok(logs.some((l) => l.includes("VP9 screen") && l.includes("recording.webm")));
      }
    } finally {
      if (prevMaxBytesEnv === undefined) delete process.env.TESTLAB_UI_VIDEO_MAX_BYTES;
      else process.env.TESTLAB_UI_VIDEO_MAX_BYTES = prevMaxBytesEnv;
      if (prevFpsEnv === undefined) delete process.env.TESTLAB_UI_VIDEO_FPS;
      else process.env.TESTLAB_UI_VIDEO_FPS = prevFpsEnv;
    }

    if (process.platform !== "win32") {
      // Fallback: when ffmpeg fails, compressPlaywrightVideo returns the original input path cleanly
      const fallbackRes = await compressPlaywrightVideo({
        inputPath: rawVideoPath,
        outputPath: path.join(dir, "fail-out.webm"),
        ffmpegBin: oldBin,
        minBytesToCompress: 1024,
      });
      assert.equal(fallbackRes.compressed, false);
      assert.equal(fallbackRes.filePath, rawVideoPath);
      assert.equal(fallbackRes.finalBytes, 64 * 1024);

      // Timeout / abort terminates ffmpeg cleanly and waits for exit before returning fallback
      const abortOut = path.join(dir, "abort-out.webm");
      const abortRes = await compressPlaywrightVideo({
        inputPath: rawVideoPath,
        outputPath: abortOut,
        ffmpegBin: slowBin,
        timeoutMs: 250,
        minBytesToCompress: 1024,
      });
      assert.equal(abortRes.compressed, false);
      assert.equal(abortRes.reason, "timeout");
      assert.equal(existsSync(abortOut), false);
    }

    // Oversized guard + skipVideoCompression logging
    uploads.length = 0;
    logs.length = 0;
    const skipped = await collectPlaywrightOutputArtifactsAndGuardianVerdict({
      pwOutputDir,
      pwReportPath: path.join(dir, "missing-report.json"),
      exitCode: 0,
      ffmpegBin: null,
      maxVideoUploadBytes: 1024,
      skipVideoCompression: true,
      uploadFile: async (relPath, filePath, contentType) => {
        uploads.push({ relPath, contentType, bytes: readFileSync(filePath).length, body: "" });
        return {} as never;
      },
      uploadArtifact: async () => ({}) as never,
      appendLog: (_stage, line) => logs.push(line),
    });
    assert.equal(skipped.videoArtifactPath, null);
    assert.equal(uploads.length, 0);
    assert.ok(logs.some((l) => l.includes("przekracza limit")));
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("PlaywrightUiExecutor releases provisioned slot in outer finally when Stage 2 throws unexpectedly", async () => {
  const workDir = mkdtempSync(path.join(tmpdir(), "testlab-ui-outer-cleanup-"));
  const packageDir = path.join(workDir, "pkg");
  mkdirSync(packageDir, { recursive: true });
  writeFileSync(path.join(packageDir, "scenario.spec.ts"), "export {};\n", "utf8");

  const cleanupCalls: Array<Record<string, unknown>> = [];
  const executor = new PlaywrightUiExecutor({});
  try {
    const fakeCtx = {
      assignment: {
        attempt_id: "att_outer_cleanup",
        run_id: "run_outer_cleanup",
        scenario_id: "fem-test",
        version_id: "fem-test@v2",
        mode: "ui",
        ui_scope: "interface_only",
        timeout_s: 60,
        target_checkout: "master",
        provision_mode: "reuse_or_build",
        requested_commit_sha: "7".repeat(40),
        environment: {
          environment_id: "env-fullmag-ui",
          target_key: "fullmag-control-room",
          target_url: "http://127.0.0.1:8080",
          capabilities: ["fullmag-checkout-provision"],
        },
        manifest: { target: "fullmag-control-room" },
      },
      workDir,
      packageDir,
      outputDir: path.join(workDir, "out"),
      signal: new AbortController().signal,
      isCancelled: () => false,
      isTimedOut: () => false,
      setTargetExecutionId: async () => {},
      emitEvent: async () => {},
      updateStage: async (stageKey: string) => {
        if (stageKey === "readiness") {
          throw new Error("Simulated Stage 2 Hub failure");
        }
      },
      appendLog: () => {},
      appendLogs: async () => {},
      flushLogs: async () => {},
      pushLiveFrame: async () => {},
      provisionFullmagCheckout: async () => ({
        targetUrl: "http://192.168.96.3:8080",
        backendApiUrl: "http://192.168.96.2:8081",
        hostUrl: null,
        checkoutId: "valid-slot-1",
        branch: "master",
        commitSha: "7".repeat(40),
        commitDate: null,
        dirty: false,
        sourceSnapshotSha256: null,
        composeProject: "fullmag-worktree-valid-slot-1-abc",
        reusedRunningGroup: true,
        backendContainer: "fullmag-worktree-valid-slot-1-abc-backend-1",
        ephemeralDir: "/tmp/testlab-ephemeral-att_outer_cleanup",
        resultsDir: "/tmp/testlab-ephemeral-att_outer_cleanup/results",
        tempDir: "/tmp/testlab-ephemeral-att_outer_cleanup/temp",
        attachedNetwork: "fullmag-worktree-valid-slot-1-abc_fullmag",
        attachedContainer: "fullmagvalid-remote-runner-runner-ui-1",
      }),
      fetchFullmagBuildIdentity: async () => null,
      cleanupFullmagEphemeralDir: async (opts: Record<string, unknown>) => {
        cleanupCalls.push(opts);
      },
      uploadArtifact: async () => ({}) as never,
      uploadFile: async () => ({}) as never,
    } as unknown as Parameters<PlaywrightUiExecutor["executeAttempt"]>[0];

    await assert.rejects(() => executor.executeAttempt(fakeCtx), /Simulated Stage 2 Hub failure/);
    assert.equal(cleanupCalls.length, 1);
    assert.equal(cleanupCalls[0]?.checkoutId, "valid-slot-1");
    assert.equal(cleanupCalls[0]?.attachedNetwork, "fullmag-worktree-valid-slot-1-abc_fullmag");
    assert.equal(cleanupCalls[0]?.timeoutMs, 120_000);

    // Also verify a Stage 1 post-provision updateStage("checkout_build", "completed") failure
    // still triggers outer finally cleanup instead of leaking the newly acquired slot.
    cleanupCalls.length = 0;
    const stage1FailCtx = {
      ...fakeCtx,
      updateStage: async (stageKey: string, status: string) => {
        if (stageKey === "checkout_build" && status === "completed") {
          throw new Error("Simulated Stage 1 completed updateStage failure");
        }
      },
    } as unknown as Parameters<PlaywrightUiExecutor["executeAttempt"]>[0];

    const stage1Result = await executor.executeAttempt(stage1FailCtx);
    assert.equal(stage1Result.status, "failed");
    assert.equal(stage1Result.verdict, "infra_error");
    assert.equal(cleanupCalls.length, 1);
    assert.equal(cleanupCalls[0]?.checkoutId, "valid-slot-1");
    assert.equal(cleanupCalls[0]?.timeoutMs, 120_000);
  } finally {
    rmSync(workDir, { recursive: true, force: true });
  }
});

test("seedControlRoomSession infers backend='fem' from Python study.engine('fem') seed when laneSpec is unset", async () => {
  let createdPayload: Record<string, unknown> | null = null;
  let sessionCreated = false;
  const srv = http.createServer(async (req, res) => {
    if (req.method === "GET" && req.url === "/v2/sessions/current") {
      if (!sessionCreated) {
        res.writeHead(404).end();
        return;
      }
      res.writeHead(200, { "content-type": "application/json" });
      res.end(
        JSON.stringify({
          session_id: "sess_fem_seed",
          name: "fmv-att_fem_seed",
          current: true,
          script: {
            script_binding_id: "bind_fem_1",
            binding_revision: 1,
          },
        }),
      );
      return;
    }
    if (req.method === "POST" && req.url === "/v2/sessions") {
      createdPayload = JSON.parse(await readRequestBody(req)) as Record<string, unknown>;
      sessionCreated = true;
      res.writeHead(201, { "content-type": "application/json" });
      res.end(
        JSON.stringify({
          session_id: "sess_fem_seed",
          name: "fmv-att_fem_seed",
          backend: createdPayload.backend,
        }),
      );
      return;
    }
    if (req.method === "GET" && req.url === "/v2/sessions/current/status") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(
        JSON.stringify({
          session: {
            session_id: "sess_fem_seed",
            session_epoch: "1",
            request_scope_epoch: "inst:1",
          },
        }),
      );
      return;
    }
    if (req.method === "POST" && req.url === "/v2/sessions/current/model/script/apply") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify({ scene_revision: 2, script_revision: 1 }));
      return;
    }
    if (req.method === "GET" && req.url === "/v2/sessions/current/model/readiness") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify({ status: "ready" }));
      return;
    }
    res.writeHead(404).end();
  });
  await new Promise<void>((r) => srv.listen(0, "127.0.0.1", r));
  const addr = srv.address();
  const port = typeof addr === "object" && addr ? addr.port : 0;
  const apiBaseUrl = `http://127.0.0.1:${port}`;
  const pkg = mkdtempSync(path.join(tmpdir(), "fmv-fem-seed-"));
  try {
    const src = '"""Example: study.engine("fdm")"""\nimport fullmag as fm\n# study.engine("fdm")\nstudy = fm.study("fem_seed")\nstudy.engine(backend="fem")\n';
    const expectedSha = createHash("sha256").update(src, "utf8").digest("hex");
    writeFileSync(path.join(pkg, "seed.py"), src, "utf8");
    const tracker = await seedControlRoomSession({
      apiBaseUrl,
      attemptId: "att_fem_seed",
      seed: { kind: "python_script", script_path: "seed.py", expected_sha256: expectedSha },
      packageDir: pkg,
      isActiveUserWorktree: false,
    });
    assert.equal(tracker.current()?.session_id, "sess_fem_seed");
    assert.equal(createdPayload?.backend, "fem");

    // Commented-out study.engine("fem") before active study.engine("fdm") must resolve to "fdm".
    const fdmSrc = '# study.engine("fem")\nimport fullmag as fm\nstudy = fm.study("fdm_seed")\nstudy.engine("fdm")\n';
    const fdmSha = createHash("sha256").update(fdmSrc, "utf8").digest("hex");
    writeFileSync(path.join(pkg, "seed_fdm.py"), fdmSrc, "utf8");
    createdPayload = null;
    sessionCreated = false;
    await seedControlRoomSession({
      apiBaseUrl,
      attemptId: "att_fdm_seed",
      seed: { kind: "python_script", script_path: "seed_fdm.py", expected_sha256: fdmSha },
      packageDir: pkg,
      isActiveUserWorktree: false,
    });
    assert.equal(createdPayload?.backend, "fdm");
  } finally {
    await new Promise<void>((r) => srv.close(() => r()));
    rmSync(pkg, { recursive: true, force: true });
  }
});

test("PlaywrightUiExecutor keeps slot network attached until after interface_and_solver observer queries complete", async () => {
  const callOrder: string[] = [];
  const workDir = mkdtempSync(path.join(tmpdir(), "fmv-observer-order-"));
  const packageDir = path.join(workDir, "pkg");
  const fakeBinDir = path.join(workDir, "bin");
  mkdirSync(packageDir, { recursive: true });
  mkdirSync(fakeBinDir, { recursive: true });
  const fakePlaywright = path.join(fakeBinDir, "playwright");
  writeFileSync(fakePlaywright, "#!/bin/sh\nexit 0\n", "utf8");
  chmodSync(fakePlaywright, 0o755);
  writeFileSync(path.join(packageDir, "scenario.spec.ts"), "export {};\n", "utf8");

  const srv = http.createServer((req, res) => {
    if (req.url === "/v2/health" || req.url === "/health") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify({ status: "ok" }));
      return;
    }
    res.writeHead(200, { "content-type": "text/html" });
    res.end("<html><body>ok</body></html>");
  });
  await new Promise<void>((r) => srv.listen(0, "127.0.0.1", r));
  const addr = srv.address();
  const port = typeof addr === "object" && addr ? addr.port : 0;
  const targetUrl = `http://127.0.0.1:${port}`;

  try {
    const fakeObserver = {
      readApplicationVersion: async () => "fullmag-test",
      resolveSolverExecutionLink: async () => {
        callOrder.push("observer.resolveSolverExecutionLink");
        return {
          targetExecutionId: "exec_ordered_1",
          status: "completed" as const,
          solverDurationMs: 42,
          resolvedProfile: "cpu_double",
          resolvedLane: null,
          resolvedSolverSpec: null,
          confirmedGpuUuid: null,
          confirmedGpuModel: null,
          femGpuReceipt: null,
          fdmGpuReceipt: null,
          resultSummary: { ok: true },
          telemetryJsonl: null,
          telemetrySummary: null,
        };
      },
    };
    const executor = new PlaywrightUiExecutor({
      observer: fakeObserver as any,
      playwrightCommandOverride: {
        command: fakePlaywright,
        args: [],
      },
    });
    const fakeCtx = {
      assignment: {
        attempt_id: "att_obs_order",
        lab_run_id: "run_obs_order",
        scenario_id: "control-room-workspace-e2e",
        version_id: "control-room-workspace-e2e@v3",
        ui_scope: "interface_and_solver",
        requested_profile: "cpu_double",
        timeout_s: 30,
        requested_commit_sha: "8".repeat(40),
        environment: {
          environment_id: "env-fullmag-ui",
          target_key: "fullmag-control-room",
          target_url: targetUrl,
          capabilities: ["fullmag-checkout-provision"],
        },
        manifest: {
          target: "fullmag-control-room",
          readiness: { skip_dom_probe: true },
        },
      },
      workDir,
      packageDir,
      outputDir: path.join(workDir, "out"),
      signal: new AbortController().signal,
      isCancelled: () => false,
      isTimedOut: () => false,
      setTargetExecutionId: async () => {},
      emitEvent: async () => {},
      updateStage: async () => {},
      appendLog: () => {},
      appendLogs: async () => {},
      flushLogs: async () => {},
      pushLiveFrame: async () => {},
      provisionFullmagCheckout: async () => ({
        targetUrl,
        backendApiUrl: targetUrl,
        hostUrl: null,
        checkoutId: "valid-slot-1",
        branch: "master",
        commitSha: "8".repeat(40),
        commitDate: null,
        dirty: false,
        sourceSnapshotSha256: null,
        composeProject: "fullmag-worktree-valid-slot-1-abc",
        reusedRunningGroup: true,
        backendContainer: "fullmag-worktree-valid-slot-1-abc-backend-1",
        ephemeralDir: "/tmp/testlab-ephemeral-att_obs_order",
        resultsDir: "/tmp/testlab-ephemeral-att_obs_order/results",
        tempDir: "/tmp/testlab-ephemeral-att_obs_order/temp",
        attachedNetwork: "fullmag-worktree-valid-slot-1-abc_fullmag",
        attachedContainer: "fullmagvalid-remote-runner-runner-ui-1",
      }),
      fetchFullmagBuildIdentity: async () => null,
      cleanupFullmagEphemeralDir: async () => {
        callOrder.push("cleanupFullmagEphemeralDir");
      },
      uploadArtifact: async () => ({}) as never,
      uploadFile: async () => ({}) as never,
    } as unknown as Parameters<PlaywrightUiExecutor["executeAttempt"]>[0];

    await executor.executeAttempt(fakeCtx);
    assert.deepEqual(callOrder, [
      "observer.resolveSolverExecutionLink",
      "cleanupFullmagEphemeralDir",
    ]);
  } finally {
    await new Promise<void>((r) => srv.close(() => r()));
    rmSync(workDir, { recursive: true, force: true });
  }
});




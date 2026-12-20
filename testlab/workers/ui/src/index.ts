import { spawn } from "node:child_process";
import { createHash, randomUUID } from "node:crypto";
import {
  existsSync,
  readdirSync,
  readFileSync,
  rmSync,
  statSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import http from "node:http";
import https from "node:https";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

import type {
  AttemptArtifactRecord,
  AttemptEvidenceRecord,
  AttemptTelemetrySummary,
  BuildIdentitySnapshot,
  ExecutionLane,
  FdmGpuExecutionReceiptV2,
  FemGpuExecutionReceiptV1,
  FunctionalVerdict,
  GuardianFinding,
  GuardianReport,
  GuardianStageMatrixEntry,
  ResolvedSolverSpec,
  TelemetrySampleRow,
  VisualHygieneVerdict,
  WebGlProfile,
  WorkerClaimAssignment,
} from "@testlab/contracts";
import {
  WorkerProtocolClient,
  WorkerRunnerLoop,
  type AttemptExecutionContext,
  type AttemptExecutionResult,
} from "@testlab/worker-common";

import {
  FullmagV2UiTargetObserverAdapter,
  type FullmagV2UiTargetObserverOptions,
} from "./fullmag-v2-observer.js";
import {
  attestWebGlRenderer,
  awaitFiveGateReadiness,
  buildWebGlChromiumArgs,
  createPlaywrightDomReadinessProbe,
  type AwaitFiveGateReadinessOptions,
  type FiveGateDomReadinessProbe,
  type FiveGateReadinessResult,
  type PlaywrightPageReadinessTarget,
  type WebGlContextHealthSnapshot,
} from "./readiness.js";
import {
  assertActiveWorktreeSessionSafe,
  decodeFmsFixtureToBase64,
  formatSessionScopeHeader,
  resolveSafePackageFile,
  seedControlRoomSession,
  SessionScopeTracker,
  type ActiveWorktreeGuardOptions,
  type SeedControlRoomSessionOptions,
  type SessionScopePin,
} from "./session-seeder.js";
import {
  claimNextUiRecorderSessionFromHub,
  createUiRecorderWorkerLoop,
  dispatchRemoteInputToCdp,
  encodeCdpInputModifiers,
  resolveCdpVirtualKeyCode,
  UiRecorderWorkerLoop,
  UiRecorderWorkerSessionRunner,
  UiWorkerBrowserMutex,
  WORKER_TUNNEL_MAX_WS_PAYLOAD_BYTES,
  type CdpModifierFlags,
  type CdpSessionLike,
  type ClaimedRecorderWorkerAssignment,
  type OpenedRecorderBrowserTarget,
  type RemoteCdpInputEvent,
  type UiRecorderWorkerLoopOptions,
  type UiRecorderWorkerSessionRunnerOptions,
} from "./recorder-worker.js";

export {
  assertActiveWorktreeSessionSafe,
  attestWebGlRenderer,
  awaitFiveGateReadiness,
  buildWebGlChromiumArgs,
  claimNextUiRecorderSessionFromHub,
  createPlaywrightDomReadinessProbe,
  createUiRecorderWorkerLoop,
  decodeFmsFixtureToBase64,
  dispatchRemoteInputToCdp,
  encodeCdpInputModifiers,
  formatSessionScopeHeader,
  FullmagV2UiTargetObserverAdapter,
  resolveCdpVirtualKeyCode,
  resolveSafePackageFile,
  seedControlRoomSession,
  SessionScopeTracker,
  UiRecorderWorkerLoop,
  UiRecorderWorkerSessionRunner,
  UiWorkerBrowserMutex,
  WORKER_TUNNEL_MAX_WS_PAYLOAD_BYTES,
  type ActiveWorktreeGuardOptions,
  type AwaitFiveGateReadinessOptions,
  type CdpModifierFlags,
  type CdpSessionLike,
  type ClaimedRecorderWorkerAssignment,
  type FiveGateDomReadinessProbe,
  type FiveGateReadinessResult,
  type FullmagV2UiTargetObserverOptions,
  type OpenedRecorderBrowserTarget,
  type PlaywrightPageReadinessTarget,
  type RemoteCdpInputEvent,
  type SeedControlRoomSessionOptions,
  type SessionScopePin,
  type UiRecorderWorkerLoopOptions,
  type UiRecorderWorkerSessionRunnerOptions,
  type WebGlContextHealthSnapshot,
};

export interface ObservedSolverExecution {
  readonly targetExecutionId: string | null;
  readonly status: string;
  readonly resolvedProfile: string | null;
  readonly resolvedLane?: ExecutionLane | null;
  readonly resolvedSolverSpec?: ResolvedSolverSpec | null;
  readonly confirmedGpuUuid?: string | null;
  readonly confirmedGpuModel?: string | null;
  readonly femGpuReceipt?: FemGpuExecutionReceiptV1 | null;
  readonly fdmGpuReceipt?: FdmGpuExecutionReceiptV2 | null;
  readonly solverDurationMs: number | null;
  readonly resultSummary: Record<string, unknown> | null;
  readonly telemetryJsonl: string | null;
  readonly telemetrySummary: Omit<AttemptTelemetrySummary, "attempt_id" | "recorded_at"> | null;
}

/**
 * Stage 2 adapter interface for Playwright UI execution (`scenario.spec.ts`)
 * and independent solver-evidence observation in `interface_and_solver` scope.
 */
export interface UiTargetObserverAdapter {
  readonly adapterId: string;
  readApplicationVersion(targetUrl: string): Promise<string | null>;
  resolveSolverExecutionLink(
    assignment: WorkerClaimAssignment,
    sessionId?: string,
  ): Promise<ObservedSolverExecution>;
}

export class HttpUiTargetObserverAdapter implements UiTargetObserverAdapter {
  readonly adapterId = "http-ui-target-observer";
  private readonly overrideTargetUrl?: string;

  constructor(options: { overrideTargetUrl?: string } = {}) {
    this.overrideTargetUrl = options.overrideTargetUrl;
  }

  private resolveTargetUrl(assignment: WorkerClaimAssignment): string {
    return (
      this.overrideTargetUrl ??
      process.env.TESTLAB_UI_TARGET_URL ??
      assignment.environment.target_url ??
      "http://target-app.internal:8080"
    ).replace(/\/+$/, "");
  }

  async readApplicationVersion(targetUrl: string): Promise<string | null> {
    const base = targetUrl.replace(/\/+$/, "");
    // 1. Fullmag Control Room backend health (`/v2/platform/health` is routed straight to Rust API in <5ms,
    //    avoiding triggering Next.js dev compilation of `/_not-found` on missing `/api/health`).
    try {
      const res = await fetch(`${base}/v2/platform/health`, {
        headers: { Accept: "application/json" },
      });
      if (res.ok) {
        const ct = res.headers.get("content-type") ?? "";
        if (ct.includes("application/json")) {
          const body = (await res.json()) as {
            version?: string;
            build_version?: string;
            commit?: string;
            status?: string;
          };
          return (
            body.build_version ??
            body.version ??
            body.commit ??
            (body.status ? `fullmag:${body.status}` : "fullmag-control-room")
          );
        }
      }
    } catch {
      // Fall through to neutral TestLab target app check.
    }
    // 2. Neutral TestLab target app (`/api/health`)
    try {
      const res = await fetch(`${base}/api/health`, {
        headers: { Accept: "application/json" },
      });
      if (res.ok) {
        const ct = res.headers.get("content-type") ?? "";
        if (ct.includes("application/json")) {
          const body = (await res.json()) as { version?: string; software_version?: string };
          if (body.software_version || body.version) {
            return body.software_version ?? body.version ?? null;
          }
        }
      }
    } catch {
      // Fallback: check frontend root responsiveness.
    }
    try {
      const res = await fetch(`${base}/`, { redirect: "manual" });
      if (res.status >= 200 && res.status < 400) {
        return "ui-target-online";
      }
    } catch {
      return null;
    }
    return null;
  }

  async resolveSolverExecutionLink(
    assignment: WorkerClaimAssignment,
    sessionId?: string,
  ): Promise<ObservedSolverExecution> {
    const baseUrl = this.resolveTargetUrl(assignment);
    const sid = sessionId ?? assignment.attempt_id;
    const deadline = Date.now() + Math.min(15_000, assignment.timeout_s * 500);
    const url = `${baseUrl}/api/testlab/executions/latest?session=${encodeURIComponent(sid)}`;

    let lastSeen: Record<string, unknown> | null = null;
    while (Date.now() < deadline) {
      try {
        const res = await fetch(url, { headers: { Accept: "application/json" } });
        if (res.ok) {
          const body = (await res.json()) as { execution?: Record<string, unknown> | null };
          if (body.execution && typeof body.execution.target_execution_id === "string") {
            lastSeen = body.execution;
            const status = String(body.execution.status ?? "");
            if (status === "completed" || status === "failed") {
              break;
            }
          } else {
            // No execution registered for this browser session; stop quickly after brief grace period.
            break;
          }
        }
      } catch {
        break;
      }
      await new Promise((r) => setTimeout(r, 200));
    }

    if (!lastSeen || typeof lastSeen.target_execution_id !== "string") {
      return {
        targetExecutionId: null,
        status: "not_found",
        resolvedProfile: null,
        solverDurationMs: null,
        resultSummary: null,
        telemetryJsonl: null,
        telemetrySummary: null,
      };
    }

    const targetExecutionId = lastSeen.target_execution_id;
    const rawTelemetryRows = Array.isArray(lastSeen.telemetry_rows)
      ? (lastSeen.telemetry_rows as Array<Record<string, unknown>>)
      : [];
    let telemetryJsonl: string | null = null;
    let telemetrySha: string | null = null;
    if (rawTelemetryRows.length > 0) {
      const boundRows: TelemetrySampleRow[] = rawTelemetryRows.map((row) => ({
        attempt_id: assignment.attempt_id,
        target_execution_id: targetExecutionId,
        t_ms: Number(row.t_ms ?? 0),
        metric: String(row.metric ?? "unknown"),
        scope: (row.scope as TelemetrySampleRow["scope"]) ?? "process",
        value: typeof row.value === "number" ? row.value : null,
        unit: String(row.unit ?? ""),
        ...(typeof row.device_id === "string" ? { device_id: row.device_id } : {}),
        ...(typeof row.unavailable_reason === "string"
          ? { unavailable_reason: row.unavailable_reason }
          : {}),
      }));
      telemetryJsonl = `${boundRows.map((r) => JSON.stringify(r)).join("\n")}\n`;
      telemetrySha = createHash("sha256").update(telemetryJsonl, "utf8").digest("hex");
    }

    const rawSummary =
      lastSeen.telemetry_summary && typeof lastSeen.telemetry_summary === "object"
        ? (lastSeen.telemetry_summary as Omit<AttemptTelemetrySummary, "attempt_id" | "recorded_at">)
        : null;

    const telemetrySummary: Omit<AttemptTelemetrySummary, "attempt_id" | "recorded_at"> | null =
      rawSummary
        ? {
            ...rawSummary,
            target_execution_id: targetExecutionId,
            telemetry_jsonl_path: telemetryJsonl ? "telemetry.jsonl" : rawSummary.telemetry_jsonl_path,
            telemetry_jsonl_sha256: telemetrySha ?? rawSummary.telemetry_jsonl_sha256,
          }
        : null;

    return {
      targetExecutionId,
      status: String(lastSeen.status ?? "unknown"),
      resolvedProfile:
        typeof lastSeen.resolved_profile === "string" ? lastSeen.resolved_profile : null,
      solverDurationMs:
        typeof lastSeen.solver_duration_ms === "number" ? lastSeen.solver_duration_ms : null,
      resultSummary:
        lastSeen.result_summary && typeof lastSeen.result_summary === "object"
          ? (lastSeen.result_summary as Record<string, unknown>)
          : null,
      telemetryJsonl,
      telemetrySummary,
    };
  }
}

function findWorkspaceNodeModules(): string {
  let cursor = path.dirname(fileURLToPath(import.meta.url));
  for (let i = 0; i < 8; i += 1) {
    const candidate = path.join(cursor, "node_modules");
    if (existsSync(path.join(candidate, "@playwright", "test"))) {
      return candidate;
    }
    const parent = path.dirname(cursor);
    if (parent === cursor) break;
    cursor = parent;
  }
  throw new Error("Unable to locate node_modules containing @playwright/test.");
}

function walkFiles(dir: string): string[] {
  if (!existsSync(dir)) return [];
  const results: string[] = [];
  for (const entry of readdirSync(dir)) {
    const full = path.join(dir, entry);
    const st = statSync(full);
    if (st.isDirectory()) {
      results.push(...walkFiles(full));
    } else if (st.isFile()) {
      results.push(full);
    }
  }
  return results.sort();
}

function killProcessGroup(pid: number | undefined, signal: NodeJS.Signals): void {
  if (!pid) return;
  try {
    process.kill(-pid, signal);
  } catch {
    try {
      process.kill(pid, signal);
    } catch {
      // Already terminated.
    }
  }
}

interface LoopbackTargetProxy {
  readonly baseUrl: string;
  readonly close: () => Promise<void>;
}

async function startLoopbackTargetProxy(upstreamUrl: string): Promise<LoopbackTargetProxy | null> {
  let parsed: URL;
  try {
    parsed = new URL(upstreamUrl);
  } catch {
    return null;
  }
  if (parsed.protocol !== "http:" || parsed.hostname === "127.0.0.1" || parsed.hostname === "localhost") {
    return null;
  }
  const upstreamHost = parsed.hostname;
  const upstreamPort = Number(parsed.port || "80");

  const sockets = new Set<net.Socket>();
  const server = http.createServer((req, res) => {
    const addr = server.address();
    const localPort = addr && typeof addr === "object" ? addr.port : 80;
    const headers: http.OutgoingHttpHeaders = { ...req.headers };
    headers.host = `127.0.0.1:${localPort}`;
    const proxyReq = http.request(
      {
        hostname: upstreamHost,
        port: upstreamPort,
        method: req.method,
        path: req.url,
        headers,
      },
      (proxyRes) => {
        res.writeHead(proxyRes.statusCode ?? 502, proxyRes.headers);
        proxyRes.pipe(res);
      },
    );
    proxyReq.on("error", (err) => {
      if (!res.headersSent) {
        res.writeHead(502, { "Content-Type": "text/plain" });
      }
      res.end(`Loopback proxy error: ${err.message}`);
    });
    req.pipe(proxyReq);
  });

  server.on("connection", (sock) => {
    sockets.add(sock);
    sock.on("close", () => sockets.delete(sock));
  });

  server.on("upgrade", (req, clientSocket, head) => {
    const addr = server.address();
    const localPort = addr && typeof addr === "object" ? addr.port : 80;
    const upstreamSocket = net.connect(upstreamPort, upstreamHost, () => {
      const headerLines: string[] = [`${req.method ?? "GET"} ${req.url ?? "/"} HTTP/1.1`];
      for (let i = 0; i < req.rawHeaders.length; i += 2) {
        const key = req.rawHeaders[i]!;
        const val = req.rawHeaders[i + 1] ?? "";
        if (key.toLowerCase() === "host") {
          headerLines.push(`Host: 127.0.0.1:${localPort}`);
        } else {
          headerLines.push(`${key}: ${val}`);
        }
      }
      upstreamSocket.write(`${headerLines.join("\r\n")}\r\n\r\n`);
      if (head && head.length > 0) upstreamSocket.write(head);
      upstreamSocket.pipe(clientSocket);
      clientSocket.pipe(upstreamSocket);
    });
    sockets.add(upstreamSocket);
    upstreamSocket.on("close", () => sockets.delete(upstreamSocket));
    upstreamSocket.on("error", () => clientSocket.destroy());
    clientSocket.on("error", () => upstreamSocket.destroy());
  });

  await new Promise<void>((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", () => {
      server.off("error", reject);
      resolve();
    });
  });

  const addr = server.address();
  const localPort = addr && typeof addr === "object" ? addr.port : 0;
  return {
    baseUrl: `http://127.0.0.1:${localPort}`,
    close: async () => {
      for (const s of sockets) {
        try {
          s.destroy();
        } catch {}
      }
      await new Promise<void>((resolve) => server.close(() => resolve()));
    },
  };
}

export { HttpUiTargetObserverAdapter as NeutralMockUiTargetObserverAdapter };

export function selectUiTargetObserverAdapter(options: {
  readonly targetKey?: string | null;
  readonly apiBaseUrl?: string;
  readonly overrideTargetUrl?: string;
  readonly scopeTracker?: SessionScopeTracker;
  readonly authToken?: string;
}): UiTargetObserverAdapter {
  const key = (options.targetKey ?? "").trim();
  if (key.startsWith("fullmag-")) {
    return new FullmagV2UiTargetObserverAdapter({
      apiBaseUrl: options.apiBaseUrl,
      overrideTargetUrl: options.overrideTargetUrl,
      scopeTracker: options.scopeTracker,
      authToken: options.authToken,
    });
  }
  return new HttpUiTargetObserverAdapter({
    overrideTargetUrl: options.overrideTargetUrl ?? options.apiBaseUrl,
  });
}

export type UiVideoRecordingMode = "on" | "retain-on-failure" | "off";

export const DEFAULT_UI_VIDEO_SIZE = { width: 960, height: 540 } as const;
export const DEFAULT_UI_VIDEO_FPS = 8;
export const DEFAULT_UI_VIDEO_CRF = 38;
export const DEFAULT_UI_VIDEO_MAX_UPLOAD_BYTES = 32 * 1024 * 1024;
const DEFAULT_UI_VIDEO_COMPRESS_MIN_BYTES = 32 * 1024;
const DEFAULT_UI_VIDEO_COMPRESS_TIMEOUT_MS = 90_000;

export function resolveUiVideoMode(
  env: NodeJS.ProcessEnv = process.env,
): UiVideoRecordingMode {
  const raw = (env.TESTLAB_UI_VIDEO_MODE ?? "").trim().toLowerCase();
  if (raw === "off" || raw === "0" || raw === "false") return "off";
  if (raw === "retain-on-failure") return "retain-on-failure";
  return "on";
}

function resolveBoundedIntEnv(
  raw: string | undefined,
  fallback: number,
  min: number,
  max: number,
): number {
  if (raw === undefined || raw.trim() === "") return fallback;
  const parsed = Number(raw);
  if (!Number.isFinite(parsed)) return fallback;
  return Math.max(min, Math.min(max, Math.trunc(parsed)));
}

export function buildPlaywrightConfigSource(options: {
  readonly packageDir: string;
  readonly timeoutMs: number;
  readonly pwOutputDir: string;
  readonly pwReportPath: string;
  readonly liveReporterPath: string;
  readonly browserBaseUrl: string;
  readonly webglProfile?: WebGlProfile;
  readonly videoMode?: UiVideoRecordingMode;
  readonly videoSize?: { readonly width: number; readonly height: number };
}): string {
  const chromiumArgs = buildWebGlChromiumArgs(options.webglProfile ?? "swiftshader");
  const videoMode = options.videoMode ?? resolveUiVideoMode();
  const videoSize = options.videoSize ?? DEFAULT_UI_VIDEO_SIZE;
  const videoConfig =
    videoMode === "off"
      ? `"off"`
      : `{ mode: ${JSON.stringify(videoMode)}, size: { width: ${Math.max(320, Math.trunc(videoSize.width))}, height: ${Math.max(180, Math.trunc(videoSize.height))} } }`;
  return `
export default {
  testDir: ${JSON.stringify(options.packageDir)},
  testMatch: ["scenario.spec.ts"],
  retries: 0,
  workers: 1,
  timeout: ${Math.max(5000, options.timeoutMs)},
  outputDir: ${JSON.stringify(options.pwOutputDir)},
  reporter: [
    ["json", { outputFile: ${JSON.stringify(options.pwReportPath)} }],
    [${JSON.stringify(options.liveReporterPath)}],
    ["list"]
  ],
  use: {
    baseURL: ${JSON.stringify(options.browserBaseUrl)},
    headless: true,
    trace: "retain-on-failure",
    screenshot: "only-on-failure",
    video: ${videoConfig},
    viewport: { width: 1920, height: 1080 },
    launchOptions: {
      args: ${JSON.stringify(chromiumArgs)}
    }
  },
  projects: [
    {
      name: "chromium",
      use: { browserName: "chromium" }
    }
  ]
};
`.trimStart();
}

export const DEFAULT_FRONTEND_WARMUP_TIMEOUT_MS = 15 * 60 * 1000;
const UI_CLEANUP_TIMEOUT_MS = 120_000;
const DEFAULT_FRONTEND_WARMUP_PROGRESS_INTERVAL_MS = 15_000;
const DEFAULT_FRONTEND_WARMUP_RETRY_DELAY_MS = 2_000;

export interface WarmUpFrontendRouteOptions {
  readonly routes?: readonly string[];
  readonly timeoutMs?: number;
  readonly progressIntervalMs?: number;
  readonly retryDelayMs?: number;
  readonly signal?: AbortSignal;
  readonly onProgress?: (elapsedMs: number, route: string) => void;
}

export interface WarmUpFrontendRouteResult {
  readonly route: string;
  readonly status: number;
  readonly elapsedMs: number;
  readonly attempts: number;
}

function sleepAbortable(ms: number, signal?: AbortSignal): Promise<void> {
  if (ms <= 0) return Promise.resolve();
  return new Promise((resolve, reject) => {
    if (signal?.aborted) {
      reject(signal.reason ?? new Error("Aborted"));
      return;
    }
    const onAbort = () => {
      clearTimeout(timer);
      reject(signal?.reason ?? new Error("Aborted"));
    };
    const timer = setTimeout(() => {
      signal?.removeEventListener("abort", onAbort);
      resolve();
    }, ms);
    timer.unref?.();
    signal?.addEventListener("abort", onAbort, { once: true });
  });
}

function makeWarmupTimeoutError(message: string): Error {
  return Object.assign(new Error(message), {
    name: "TimeoutError",
    code: "FRONTEND_WARMUP_TIMED_OUT",
    nonRetryable: true,
  });
}

function validateWarmupBaseUrl(targetUrl: string): string {
  let parsed: URL;
  try {
    parsed = new URL(targetUrl);
  } catch {
    throw Object.assign(new Error(`Nieprawidłowy adres URL frontendu: '${targetUrl}'.`), {
      nonRetryable: true,
    });
  }
  if ((parsed.protocol !== "http:" && parsed.protocol !== "https:") || parsed.username || parsed.password) {
    throw Object.assign(
      new Error(`Oczekiwano adresu HTTP(S) frontendu bez osadzonych poświadczeń: '${targetUrl}'.`),
      { nonRetryable: true },
    );
  }
  return targetUrl.replace(/\/+$/, "");
}

function requestFrontendRouteOnce(
  baseUrl: string,
  route: string,
  timeoutMs: number,
  signal?: AbortSignal,
): Promise<{ status: number }> {
  const normalizedRoute = route.startsWith("/") ? route : `/${route}`;
  const url = new URL(`${baseUrl}${normalizedRoute}`);
  const requestFn = url.protocol === "https:" ? https.request : http.request;

  return new Promise((resolve, reject) => {
    if (signal?.aborted) {
      reject(signal.reason ?? new Error("Frontend warmup aborted."));
      return;
    }

    let settled = false;
    let gotResponse = false;
    const wallClockMs = Math.max(1, Math.trunc(timeoutMs));
    let wallTimer: NodeJS.Timeout | undefined;
    const finish = (err: unknown, value?: { status: number }) => {
      if (settled) return;
      settled = true;
      if (wallTimer) clearTimeout(wallTimer);
      signal?.removeEventListener("abort", onAbort);
      if (err) reject(err);
      else resolve(value!);
    };

    const req = requestFn(url, {
      method: "GET",
      agent: false,
      headers: {
        Accept: "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
        Connection: "close",
      },
    });

    const onAbort = () => {
      const reason = signal?.reason ?? new Error("Frontend warmup aborted.");
      req.destroy(reason instanceof Error ? reason : new Error(String(reason)));
      finish(reason);
    };
    signal?.addEventListener("abort", onAbort, { once: true });

    const onTimeout = () => {
      const err = makeWarmupTimeoutError(
        `Przekroczono czas odpowiedzi dla GET ${normalizedRoute} (${Math.round(wallClockMs / 1000)} s).`,
      );
      req.destroy(err);
      finish(err);
    };
    wallTimer = setTimeout(onTimeout, wallClockMs);
    wallTimer.unref?.();
    req.setTimeout(wallClockMs, onTimeout);

    req.on("error", (err) => finish(err));
    req.once("close", () => {
      if (!gotResponse) {
        finish(new Error(`Połączenie dla GET ${normalizedRoute} zostało zamknięte bez odpowiedzi.`));
      }
    });
    req.once("response", (res) => {
      gotResponse = true;
      const status = res.statusCode ?? 0;
      res.on("error", (err) => finish(err));
      res.once("close", () => {
        if (!res.complete) {
          finish(new Error(`Połączenie dla GET ${normalizedRoute} zostało przerwane przed końcem odpowiedzi.`));
        }
      });
      res.once("end", () => finish(null, { status }));
      res.resume();
    });

    req.end();
  });
}

/**
 * Warms up a Control Room frontend route (default `/workspace`, fallback `/home`) before launching
 * Playwright so cold Next.js dev webpack compilation completes inside Stage 2 (`readiness`) instead
 * of tripping Playwright's `page.goto` timeout.
 */
export async function warmUpFrontendRoute(
  targetUrl: string,
  options: WarmUpFrontendRouteOptions = {},
): Promise<WarmUpFrontendRouteResult> {
  const baseUrl = validateWarmupBaseUrl(targetUrl);
  const routes = options.routes && options.routes.length > 0 ? options.routes : ["/workspace", "/home"];
  const timeoutMs =
    typeof options.timeoutMs === "number" && Number.isFinite(options.timeoutMs) && options.timeoutMs >= 1
      ? Math.trunc(options.timeoutMs)
      : DEFAULT_FRONTEND_WARMUP_TIMEOUT_MS;
  const progressIntervalMs =
    typeof options.progressIntervalMs === "number" && Number.isFinite(options.progressIntervalMs)
      ? Math.max(0, Math.trunc(options.progressIntervalMs))
      : DEFAULT_FRONTEND_WARMUP_PROGRESS_INTERVAL_MS;
  const retryDelayMs =
    typeof options.retryDelayMs === "number" && Number.isFinite(options.retryDelayMs)
      ? Math.max(0, Math.trunc(options.retryDelayMs))
      : DEFAULT_FRONTEND_WARMUP_RETRY_DELAY_MS;

  const startedAt = Date.now();
  const deadline = startedAt + timeoutMs;
  let activeRoute = routes[0] ?? "/workspace";
  let attempts = 0;

  const progressTimer =
    progressIntervalMs > 0 && options.onProgress
      ? setInterval(() => {
          options.onProgress?.(Date.now() - startedAt, activeRoute);
        }, progressIntervalMs)
      : null;
  progressTimer?.unref?.();

  try {
    let lastError: Error | null = null;
    for (const route of routes) {
      activeRoute = route;
      let serverErrors = 0;
      for (;;) {
        options.signal?.throwIfAborted();
        const remainingMs = deadline - Date.now();
        if (remainingMs <= 0) {
          throw (
            lastError ??
            makeWarmupTimeoutError(
              `Przekroczono czas rozgrzewania frontendu (${Math.round(timeoutMs / 1000)} s) dla ${baseUrl}${route}.`,
            )
          );
        }

        attempts += 1;
        try {
          const { status } = await requestFrontendRouteOnce(baseUrl, route, remainingMs, options.signal);
          if (status >= 200 && status < 400) {
            return {
              route,
              status,
              elapsedMs: Date.now() - startedAt,
              attempts,
            };
          }
          if (status === 404) {
            lastError = new Error(`Frontend ${targetUrl}${route} zwrócił HTTP 404.`);
            break;
          }
          if (status >= 500) {
            serverErrors += 1;
            const err = new Error(`Frontend ${targetUrl}${route} zwrócił HTTP ${status}.`);
            lastError = err;
            if (serverErrors >= 3 || deadline - Date.now() <= retryDelayMs) {
              throw Object.assign(err, { nonRetryable: true });
            }
            await sleepAbortable(retryDelayMs, options.signal);
            continue;
          }
          throw Object.assign(
            new Error(`Frontend ${targetUrl}${route} zwrócił nieoczekiwany status HTTP ${status}.`),
            { nonRetryable: true },
          );
        } catch (err) {
          options.signal?.throwIfAborted();
          const errorObj = err instanceof Error ? err : new Error(String(err));
          if ((errorObj as { nonRetryable?: boolean }).nonRetryable) {
            throw errorObj;
          }
          lastError = errorObj;
          const remainingAfterErr = deadline - Date.now();
          if (remainingAfterErr <= retryDelayMs) {
            throw errorObj;
          }
          await sleepAbortable(Math.min(retryDelayMs, remainingAfterErr), options.signal);
        }
      }
    }
    throw (
      lastError ??
      new Error(`Frontend pod adresem ${targetUrl} nie odpowiedział na żadną trasę rozgrzewania (${routes.join(", ")}).`)
    );
  } finally {
    if (progressTimer) clearInterval(progressTimer);
  }
}

export interface PlaywrightUiExecutorOptions {
  readonly observer?: UiTargetObserverAdapter;
  readonly overrideTargetUrl?: string;
  readonly playwrightCommandOverride?: {
    readonly command: string;
    readonly args: readonly string[];
  };
}

export interface CollectedPlaywrightGuardianOutcome {
  readonly traceArtifactPath: string | null;
  readonly traceArtifactSha: string | null;
  readonly videoArtifactPath: string | null;
  readonly guardianReport: GuardianReport | null;
  readonly guardianSummary: Record<string, unknown> | null;
  readonly visualHygiene: VisualHygieneVerdict;
  readonly functionalVerdict: FunctionalVerdict;
  readonly onlyGuardianSoftCheckFailed: boolean;
}

function stripAnsiEscapeCodes(input: string): string {
  return input.replace(/\u001b\[[0-9;]*m/g, "");
}

function isGuardianSoftAssertionErrorMessage(rawMessage: string): boolean {
  const clean = stripAnsiEscapeCodes(rawMessage);
  return /GuardianSuite (?:failed findings|escalated warnings) on /.test(clean);
}

export function didPlaywrightFailOnlyOnGuardianSoftChecks(pwReportPath: string): boolean {
  if (!existsSync(pwReportPath)) return false;
  try {
    const parsed = JSON.parse(readFileSync(pwReportPath, "utf8")) as {
      errors?: ReadonlyArray<{ message?: unknown }>;
      suites?: ReadonlyArray<unknown>;
    };
    if (!parsed || typeof parsed !== "object") return false;
    if (Array.isArray(parsed.errors) && parsed.errors.length > 0) {
      return false;
    }

    let executedResults = 0;
    const errorMessages: string[] = [];
    let sawTimeoutOrInterrupt = false;

    const visitSuite = (suiteNode: unknown): void => {
      if (!suiteNode || typeof suiteNode !== "object") return;
      const rec = suiteNode as {
        suites?: ReadonlyArray<unknown>;
        specs?: ReadonlyArray<{
          tests?: ReadonlyArray<{
            results?: ReadonlyArray<{
              status?: unknown;
              errors?: ReadonlyArray<{ message?: unknown }>;
              error?: { message?: unknown };
            }>;
          }>;
        }>;
      };
      for (const spec of rec.specs ?? []) {
        for (const t of spec.tests ?? []) {
          for (const res of t.results ?? []) {
            executedResults += 1;
            if (res.status === "timedOut" || res.status === "interrupted") {
              sawTimeoutOrInterrupt = true;
            }
            const errs = Array.isArray(res.errors)
              ? res.errors
              : res.error
                ? [res.error]
                : [];
            for (const e of errs) {
              const msg = typeof e?.message === "string" ? e.message : String(e ?? "");
              errorMessages.push(msg);
            }
            if (res.status === "failed" && errs.length === 0) {
              errorMessages.push("UNKNOWN_PLAYWRIGHT_TEST_FAILURE");
            }
          }
        }
      }
      for (const child of rec.suites ?? []) {
        visitSuite(child);
      }
    };

    for (const rootSuite of parsed.suites ?? []) {
      visitSuite(rootSuite);
    }

    if (sawTimeoutOrInterrupt || executedResults === 0 || errorMessages.length === 0) {
      return false;
    }
    return errorMessages.every((msg) => isGuardianSoftAssertionErrorMessage(msg));
  } catch {
    return false;
  }
}

export function mergeGuardianReports(reports: readonly GuardianReport[]): GuardianReport | null {
  if (reports.length === 0) return null;
  if (reports.length === 1) {
    const single = reports[0]!;
    const findings = Array.isArray(single.findings) ? single.findings : [];
    const matrix = Array.isArray(single.matrix) ? single.matrix : [];
    const failedCount =
      typeof single.failed_count === "number"
        ? single.failed_count
        : findings.filter((f) => f.severity === "failed").length;
    const warningCount =
      typeof single.warning_count === "number"
        ? single.warning_count
        : findings.filter((f) => f.severity === "warning").length;
    const status = failedCount > 0 ? "failed" : warningCount > 0 ? "warning" : "clean";
    return {
      schema_version: "fullmagvalid/guardian-report-v1",
      stage_id: single.stage_id,
      mode: single.mode,
      status,
      visual_hygiene: status,
      failed_count: failedCount,
      warning_count: warningCount,
      findings,
      matrix,
      annotated_screenshots: Array.isArray(single.annotated_screenshots)
        ? single.annotated_screenshots
        : [],
      generated_at: single.generated_at ?? new Date().toISOString(),
    };
  }

  const combinedFindings: GuardianFinding[] = [];
  const combinedMatrix: GuardianStageMatrixEntry[] = [];
  const screenshotSet = new Set<string>();
  let latestGeneratedAt: string | undefined;
  let lastStageId: string | undefined;
  let hasFullMatrix = false;

  for (const rep of reports) {
    if (Array.isArray(rep.findings)) {
      combinedFindings.push(...rep.findings);
    }
    if (Array.isArray(rep.matrix)) {
      combinedMatrix.push(...rep.matrix);
    }
    for (const shot of rep.annotated_screenshots ?? []) {
      if (typeof shot === "string" && shot.trim()) {
        screenshotSet.add(shot.trim());
      }
    }
    if (rep.stage_id) lastStageId = rep.stage_id;
    if (rep.mode === "full_matrix") hasFullMatrix = true;
    if (rep.generated_at) latestGeneratedAt = rep.generated_at;
  }

  const failedCount = combinedFindings.filter((f) => f.severity === "failed").length;
  const warningCount = combinedFindings.filter((f) => f.severity === "warning").length;
  const status = failedCount > 0 ? "failed" : warningCount > 0 ? "warning" : "clean";

  return {
    schema_version: "fullmagvalid/guardian-report-v1",
    stage_id: lastStageId,
    mode: hasFullMatrix ? "full_matrix" : "quick",
    status,
    visual_hygiene: status,
    failed_count: failedCount,
    warning_count: warningCount,
    findings: combinedFindings,
    matrix: combinedMatrix,
    annotated_screenshots: Array.from(screenshotSet),
    generated_at: latestGeneratedAt ?? new Date().toISOString(),
  };
}

export function buildCompactGuardianSummary(
  report: GuardianReport,
): Record<string, unknown> {
  const stageIds = Array.from(
    new Set(
      [
        ...report.matrix.map((m) => m.stage_id),
        ...report.findings.map((f) => f.stage_id),
        ...(report.stage_id ? [report.stage_id] : []),
      ].filter((id): id is string => typeof id === "string" && id.trim().length > 0),
    ),
  );
  const findingCodes = Array.from(
    new Set(
      report.findings
        .map((f) => f.code)
        .filter((code): code is string => typeof code === "string" && code.trim().length > 0),
    ),
  );
  return {
    schema_version: report.schema_version ?? "fullmagvalid/guardian-report-v1",
    status: report.status,
    visual_hygiene: report.visual_hygiene ?? report.status,
    failed_count: report.failed_count,
    warning_count: report.warning_count,
    findings_count: report.findings.length,
    matrix_cells_count: report.matrix.length,
    stage_ids: stageIds,
    finding_codes: findingCodes,
    annotated_screenshots: [...(report.annotated_screenshots ?? [])],
    generated_at: report.generated_at ?? null,
  };
}

export interface CompressedVideoResult {
  readonly filePath: string;
  readonly compressed: boolean;
  readonly originalBytes: number;
  readonly finalBytes: number;
  readonly durationMs: number;
  readonly reason?: string;
}

function isRegularFile(filePath: string): boolean {
  try {
    return statSync(filePath).isFile();
  } catch {
    return false;
  }
}

export function findPlaywrightFfmpegBinary(
  env: NodeJS.ProcessEnv = process.env,
  extraRoots: readonly string[] = [],
  platform: NodeJS.Platform = process.platform,
): string | null {
  const explicit = (env.TESTLAB_FFMPEG_BIN ?? "").trim();
  if (explicit && isRegularFile(explicit)) {
    return explicit;
  }

  const platformRoots: string[] = [];
  if (platform === "win32") {
    const localAppData = (env.LOCALAPPDATA ?? "").trim();
    if (localAppData) {
      platformRoots.push(path.join(localAppData, "ms-playwright"));
    }
    platformRoots.push(path.join(os.homedir(), "AppData", "Local", "ms-playwright"));
  } else if (platform === "darwin") {
    platformRoots.push(path.join(os.homedir(), "Library", "Caches", "ms-playwright"));
  } else {
    platformRoots.push("/ms-playwright", path.join(os.homedir(), ".cache", "ms-playwright"));
  }

  const candidateRoots = Array.from(
    new Set(
      [...extraRoots, env.PLAYWRIGHT_BROWSERS_PATH, ...platformRoots]
        .map((p) => (p ?? "").trim())
        .filter(Boolean),
    ),
  );
  const binNames =
    platform === "win32"
      ? ["ffmpeg-win64.exe", "ffmpeg.exe", "ffmpeg"]
      : platform === "darwin"
        ? ["ffmpeg-mac", "ffmpeg"]
        : ["ffmpeg-linux", "ffmpeg"];

  for (const root of candidateRoots) {
    if (!existsSync(root)) continue;
    try {
      const dirs = readdirSync(root, { withFileTypes: true })
        .filter((e) => e.isDirectory() && e.name.startsWith("ffmpeg-"))
        .map((e) => e.name)
        .sort((a, b) => b.localeCompare(a, undefined, { numeric: true }));
      for (const dir of dirs) {
        for (const binName of binNames) {
          const full = path.join(root, dir, binName);
          if (isRegularFile(full)) return full;
        }
      }
    } catch {
      // Continue scanning fallback roots.
    }
  }
  return null;
}

export async function compressPlaywrightVideo(options: {
  readonly inputPath: string;
  readonly outputPath: string;
  readonly ffmpegBin?: string | null;
  readonly fps?: number;
  readonly crf?: number;
  readonly timeoutMs?: number;
  readonly minBytesToCompress?: number;
  readonly signal?: AbortSignal;
}): Promise<CompressedVideoResult> {
  const startedAt = Date.now();
  const originalBytes = isRegularFile(options.inputPath) ? statSync(options.inputPath).size : 0;
  const minBytes = options.minBytesToCompress ?? DEFAULT_UI_VIDEO_COMPRESS_MIN_BYTES;
  if (originalBytes <= 0 || originalBytes < minBytes) {
    return {
      filePath: options.inputPath,
      compressed: false,
      originalBytes,
      finalBytes: originalBytes,
      durationMs: Date.now() - startedAt,
      reason: "below_threshold",
    };
  }
  if (options.signal?.aborted) {
    return {
      filePath: options.inputPath,
      compressed: false,
      originalBytes,
      finalBytes: originalBytes,
      durationMs: Date.now() - startedAt,
      reason: "aborted",
    };
  }

  const ffmpegBin =
    options.ffmpegBin !== undefined ? options.ffmpegBin : findPlaywrightFfmpegBinary();
  if (!ffmpegBin) {
    return {
      filePath: options.inputPath,
      compressed: false,
      originalBytes,
      finalBytes: originalBytes,
      durationMs: Date.now() - startedAt,
      reason: "ffmpeg_unavailable",
    };
  }

  const fps = Math.max(
    2,
    Math.min(
      30,
      Math.trunc(
        options.fps ??
          resolveBoundedIntEnv(process.env.TESTLAB_UI_VIDEO_FPS, DEFAULT_UI_VIDEO_FPS, 2, 30),
      ),
    ),
  );
  const crf = Math.max(
    24,
    Math.min(
      50,
      Math.trunc(
        options.crf ??
          resolveBoundedIntEnv(process.env.TESTLAB_UI_VIDEO_CRF, DEFAULT_UI_VIDEO_CRF, 24, 50),
      ),
    ),
  );
  const timeoutMs = Math.max(200, Math.trunc(options.timeoutMs ?? DEFAULT_UI_VIDEO_COMPRESS_TIMEOUT_MS));

  const args = [
    "-y",
    "-hide_banner",
    "-loglevel",
    "error",
    "-i",
    options.inputPath,
    "-an",
    "-r",
    String(fps),
    "-c:v",
    "libvpx-vp9",
    "-tune-content",
    "screen",
    "-crf",
    String(crf),
    "-b:v",
    "0",
    "-deadline",
    "good",
    "-cpu-used",
    "5",
    "-row-mt",
    "1",
    "-pix_fmt",
    "yuv420p",
    "-f",
    "webm",
    options.outputPath,
  ];

  const exitResult = await new Promise<{ ok: boolean; reason?: string }>((resolve) => {
    let settled = false;
    let terminatedReason: string | null = null;
    let sigkillTimer: ReturnType<typeof setTimeout> | undefined;
    let hardEscapeTimer: ReturnType<typeof setTimeout> | undefined;

    const child = spawn(ffmpegBin, args, {
      stdio: ["ignore", "ignore", "pipe"],
      detached: process.platform !== "win32",
    });
    const stderrChunks: Buffer[] = [];
    child.stderr?.on("data", (chunk: Buffer) => {
      if (stderrChunks.length < 16) stderrChunks.push(chunk);
    });

    const cleanupTimers = () => {
      clearTimeout(timeoutTimer);
      if (sigkillTimer !== undefined) clearTimeout(sigkillTimer);
      if (hardEscapeTimer !== undefined) clearTimeout(hardEscapeTimer);
      options.signal?.removeEventListener("abort", onAbort);
    };

    const finish = (res: { ok: boolean; reason?: string }) => {
      if (settled) return;
      settled = true;
      cleanupTimers();
      resolve(res);
    };

    const terminateChild = (reason: string) => {
      if (terminatedReason !== null || settled) return;
      terminatedReason = reason;
      killProcessGroup(child.pid, "SIGTERM");
      // Wait for child close before resolving so outputPath unlink never races an active ffmpeg writer.
      sigkillTimer = setTimeout(() => {
        killProcessGroup(child.pid, "SIGKILL");
      }, 1_500);
      sigkillTimer.unref();
      hardEscapeTimer = setTimeout(() => {
        finish({ ok: false, reason });
      }, 4_000);
      hardEscapeTimer.unref();
    };

    const onAbort = () => terminateChild("aborted");
    const timeoutTimer = setTimeout(() => terminateChild("timeout"), timeoutMs);
    timeoutTimer.unref();

    if (options.signal) {
      if (options.signal.aborted) {
        onAbort();
      } else {
        options.signal.addEventListener("abort", onAbort, { once: true });
      }
    }

    child.on("error", (err) => finish({ ok: false, reason: err.message }));
    child.on("close", (code) => {
      if (terminatedReason !== null) {
        finish({ ok: false, reason: terminatedReason });
        return;
      }
      if (code === 0) {
        finish({ ok: true });
      } else {
        const stderr = Buffer.concat(stderrChunks).toString("utf8").trim().slice(0, 160);
        finish({ ok: false, reason: stderr || `exit_${String(code)}` });
      }
    });
  });

  if (exitResult.ok && isRegularFile(options.outputPath)) {
    const compressedBytes = statSync(options.outputPath).size;
    if (compressedBytes > 0 && compressedBytes < originalBytes) {
      return {
        filePath: options.outputPath,
        compressed: true,
        originalBytes,
        finalBytes: compressedBytes,
        durationMs: Date.now() - startedAt,
      };
    }
  }

  try {
    if (existsSync(options.outputPath)) {
      rmSync(options.outputPath, { force: true });
    }
  } catch {
    // Best-effort cleanup of unused compressed output.
  }

  return {
    filePath: options.inputPath,
    compressed: false,
    originalBytes,
    finalBytes: originalBytes,
    durationMs: Date.now() - startedAt,
    reason: exitResult.ok ? "not_smaller" : exitResult.reason,
  };
}

function formatCompactBytes(bytes: number): string {
  if (bytes >= 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MiB`;
  if (bytes >= 1024) return `${(bytes / 1024).toFixed(1)} KiB`;
  return `${bytes} B`;
}

export async function collectPlaywrightOutputArtifactsAndGuardianVerdict(options: {
  readonly pwOutputDir: string;
  readonly pwReportPath: string;
  readonly exitCode: number | null;
  readonly uploadFile: AttemptExecutionContext["uploadFile"];
  readonly uploadArtifact: AttemptExecutionContext["uploadArtifact"];
  readonly appendLog?: AttemptExecutionContext["appendLog"];
  readonly ffmpegBin?: string | null;
  readonly maxVideoUploadBytes?: number;
  readonly minBytesToCompress?: number;
  readonly signal?: AbortSignal;
  readonly skipVideoCompression?: boolean;
}): Promise<CollectedPlaywrightGuardianOutcome> {
  let traceArtifactPath: string | null = null;
  let traceArtifactSha: string | null = null;
  let videoArtifactPath: string | null = null;
  const pwFiles = [...walkFiles(options.pwOutputDir)].sort((a, b) => a.localeCompare(b));
  const parsedGuardianReports: GuardianReport[] = [];
  const uploadedGuardianPngNames = new Set<string>();
  let screenshotIdx = 0;
  let videoIdx = 0;
  const maxVideoUploadBytes =
    options.maxVideoUploadBytes ??
    resolveBoundedIntEnv(
      process.env.TESTLAB_UI_VIDEO_MAX_BYTES,
      DEFAULT_UI_VIDEO_MAX_UPLOAD_BYTES,
      1024 * 1024,
      128 * 1024 * 1024,
    );

  for (const fullFile of pwFiles) {
    const origBase = path.basename(fullFile);
    const base = origBase.toLowerCase();
    if (base === "trace.zip") {
      try {
        const uploaded = await options.uploadFile("trace.zip", fullFile, "application/zip", "observer");
        traceArtifactPath = uploaded.relative_path;
        traceArtifactSha = uploaded.sha256;
      } catch (traceErr) {
        const msg = traceErr instanceof Error ? traceErr.message : String(traceErr);
        options.appendLog?.("execution", `Ostrzeżenie: pominięto upload trace.zip (${msg}).`, "stderr");
      }
    } else if (base.endsWith(".webm")) {
      videoIdx += 1;
      const targetRelPath = videoIdx === 1 ? "recording.webm" : `recordings/recording-${videoIdx}.webm`;
      const compressedTempPath = path.join(
        os.tmpdir(),
        `fmv-vp9-${process.pid}-${randomUUID()}.webm`,
      );
      try {
        const rawBytes = isRegularFile(fullFile) ? statSync(fullFile).size : 0;
        const comp: CompressedVideoResult = options.skipVideoCompression
          ? {
              filePath: fullFile,
              compressed: false,
              originalBytes: rawBytes,
              finalBytes: rawBytes,
              durationMs: 0,
              reason: "skipped_after_abort",
            }
          : await compressPlaywrightVideo({
              inputPath: fullFile,
              outputPath: compressedTempPath,
              ffmpegBin: options.ffmpegBin,
              minBytesToCompress: options.minBytesToCompress,
              signal: options.signal,
            });
        if (comp.finalBytes <= 0) {
          options.appendLog?.(
            "execution",
            `Ostrzeżenie: pominięto puste nagranie wideo (${origBase}).`,
            "stderr",
          );
        } else if (comp.finalBytes > maxVideoUploadBytes) {
          options.appendLog?.(
            "execution",
            `Ostrzeżenie: nagranie ${targetRelPath} przekracza limit ${formatCompactBytes(maxVideoUploadBytes)} (${formatCompactBytes(comp.finalBytes)}); pominięto upload.`,
            "stderr",
          );
        } else {
          const uploaded = await options.uploadFile(targetRelPath, comp.filePath, "video/webm", "observer");
          if (!videoArtifactPath) {
            videoArtifactPath = uploaded.relative_path;
          }
          if (comp.compressed) {
            const savedPct = Math.max(
              0,
              Math.round((1 - comp.finalBytes / Math.max(1, comp.originalBytes)) * 100),
            );
            options.appendLog?.(
              "execution",
              `Nagranie testu zapisano jako ${targetRelPath} (VP9 screen, ${formatCompactBytes(comp.originalBytes)} → ${formatCompactBytes(comp.finalBytes)}, -${savedPct}%, ${(comp.durationMs / 1000).toFixed(1)} s).`,
              "system",
            );
          } else {
            const reasonNote =
              comp.reason && comp.reason !== "below_threshold"
                ? ` — użyto oryginalnego WebM (${comp.reason})`
                : "";
            options.appendLog?.(
              "execution",
              `Nagranie testu zapisano jako ${targetRelPath} (${formatCompactBytes(comp.finalBytes)}${reasonNote}).`,
              "system",
            );
          }
        }
      } catch (videoErr) {
        const msg = videoErr instanceof Error ? videoErr.message : String(videoErr);
        options.appendLog?.(
          "execution",
          `Ostrzeżenie: pominięto upload nagrania ${targetRelPath} (${msg}).`,
          "stderr",
        );
      } finally {
        try {
          if (existsSync(compressedTempPath)) {
            rmSync(compressedTempPath, { force: true });
          }
        } catch {
          // Best-effort temp cleanup.
        }
      }
    } else if (base === "guardian-report.json") {
      try {
        const parsed = JSON.parse(readFileSync(fullFile, "utf8")) as GuardianReport;
        if (parsed && typeof parsed === "object" && Array.isArray(parsed.findings)) {
          parsedGuardianReports.push(parsed);
        }
      } catch (reportErr) {
        const msg = reportErr instanceof Error ? reportErr.message : String(reportErr);
        options.appendLog?.(
          "execution",
          `Ostrzeżenie: nie udało się odczytać guardian-report.json (${msg}).`,
          "stderr",
        );
      }
    } else if (base.startsWith("guardian-") && base.endsWith(".png")) {
      let targetRelPath = `guardian/${origBase}`;
      if (uploadedGuardianPngNames.has(targetRelPath.toLowerCase())) {
        let suffix = 2;
        const stem = origBase.slice(0, -4);
        while (uploadedGuardianPngNames.has(`guardian/${stem}-${suffix}.png`.toLowerCase())) {
          suffix += 1;
        }
        targetRelPath = `guardian/${stem}-${suffix}.png`;
      }
      uploadedGuardianPngNames.add(targetRelPath.toLowerCase());
      try {
        await options.uploadFile(targetRelPath, fullFile, "image/png", "observer");
      } catch {
        // Best-effort Guardian heatmap PNG upload.
      }
    } else if (base.endsWith(".png")) {
      screenshotIdx += 1;
      try {
        await options.uploadFile(
          `screenshots/failure-${screenshotIdx}.png`,
          fullFile,
          "image/png",
          "observer",
        );
      } catch {
        // Best-effort failure screenshot upload.
      }
    }
  }

  const mergedReport = mergeGuardianReports(parsedGuardianReports);
  let guardianSummary: Record<string, unknown> | null = null;
  let visualHygiene: VisualHygieneVerdict = "not_applicable";

  if (mergedReport) {
    visualHygiene = mergedReport.visual_hygiene ?? mergedReport.status;
    guardianSummary = buildCompactGuardianSummary(mergedReport);
    try {
      await options.uploadArtifact(
        "guardian/guardian-report.json",
        `${JSON.stringify(mergedReport, null, 2)}\n`,
        "application/json; charset=utf-8",
        "observer",
      );
    } catch {
      // Best-effort cumulative Guardian JSON upload.
    }
  }

  const onlyGuardianSoftCheckFailed =
    options.exitCode !== 0 &&
    mergedReport !== null &&
    didPlaywrightFailOnlyOnGuardianSoftChecks(options.pwReportPath);

  const functionalVerdict: FunctionalVerdict =
    options.exitCode === 0 || onlyGuardianSoftCheckFailed ? "passed" : "failed";

  return {
    traceArtifactPath,
    traceArtifactSha,
    videoArtifactPath,
    guardianReport: mergedReport,
    guardianSummary,
    visualHygiene,
    functionalVerdict,
    onlyGuardianSoftCheckFailed,
  };
}

export class PlaywrightUiExecutor {
  private readonly explicitObserver?: UiTargetObserverAdapter;
  private readonly overrideTargetUrl?: string;
  private readonly playwrightCommandOverride?: {
    readonly command: string;
    readonly args: readonly string[];
  };

  constructor(options: PlaywrightUiExecutorOptions = {}) {
    this.explicitObserver = options.observer;
    this.overrideTargetUrl = options.overrideTargetUrl;
    this.playwrightCommandOverride = options.playwrightCommandOverride;
  }

  async executeAttempt(ctx: AttemptExecutionContext): Promise<AttemptExecutionResult> {
    const { assignment } = ctx;
    const specPath = path.join(ctx.packageDir, "scenario.spec.ts");
    if (!existsSync(specPath)) {
      await ctx.updateStage("checkout_build", "skipped", {
        summary: "Pominięto — brak pliku scenario.spec.ts w pakiecie.",
      });
      await ctx.updateStage("readiness", "skipped", {
        summary: "Pominięto — brak pliku wykonawczego.",
      });
      await ctx.updateStage("execution", "failed", {
        summary: "Pakiet wersji nie zawiera pliku scenario.spec.ts (szkic nieopublikowany).",
      });
      ctx.appendLog(
        "execution",
        "BŁĄD: Pakiet scenariusza UI nie zawiera pliku scenario.spec.ts. Użyj `testlab publish` lub dołącz plik wykonawczy przed uruchomieniem.",
        "stderr",
      );
      await ctx.flushLogs();
      await ctx.emitEvent({
        level: "error",
        event_type: "ui.missing_entrypoint",
        message: "Pakiet scenariusza UI nie zawiera pliku scenario.spec.ts.",
      });
      return {
        status: "failed",
        verdict: "incomplete",
        verifyArtifacts: true,
        message: "Brak pliku scenario.spec.ts w pakiecie wersji.",
      };
    }

    // ── Stage 1: Target checkout build / container provisioning ──
    let targetUrl = (
      this.overrideTargetUrl ??
      process.env.TESTLAB_UI_TARGET_URL ??
      assignment.environment.target_url ??
      "http://target-app.internal:8080"
    ).replace(/\/+$/, "");
    let resolvedCommitSha: string | null = null;
    let resolvedCommitDate: string | null = null;
    let detectedBuildIdentity: BuildIdentitySnapshot | null = null;
    let provisionedBackendApiUrl: string | null = null;
    let provisionedLabel: string | null = null;
    let provisionedCheckoutId: string | null = null;
    let ephemeralBackendContainer: string | null = null;
    let ephemeralDir: string | null = null;
    let ephemeralResultsDir: string | null = null;
    let ephemeralTempDir: string | null = null;
    let attachedNetwork: string | null = null;
    let attachedContainer: string | null = null;

    const cleanupEphemeralIfAllocated = async (): Promise<void> => {
      if (!provisionedCheckoutId || (!ephemeralDir && !attachedNetwork)) return;
      const targetDir = ephemeralDir;
      const targetContainer = ephemeralBackendContainer;
      const targetNetwork = attachedNetwork;
      const targetRunnerContainer = attachedContainer;
      ephemeralDir = null;
      attachedNetwork = null;
      try {
        await ctx.cleanupFullmagEphemeralDir({
          checkoutId: provisionedCheckoutId,
          backendContainer: targetContainer,
          ephemeralDir: targetDir,
          attachedNetwork: targetNetwork,
          attachedContainer: targetRunnerContainer,
          stageKey: "execution",
          timeoutMs: UI_CLEANUP_TIMEOUT_MS,
        });
      } catch (cleanupErr) {
        const msg = cleanupErr instanceof Error ? cleanupErr.message : String(cleanupErr);
        ctx.appendLog(
          "execution",
          `[CLEANUP] Nie potwierdzono zwolnienia zasobów (${targetDir ?? "brak katalogu"}, sieć ${targetNetwork ?? "brak"}). ${msg}`,
          "stderr",
        );
      }
      await ctx.flushLogs();
    };

    const wantsFullmagProvision =
      Boolean(assignment.target_checkout) ||
      assignment.environment.capabilities.includes("fullmag-checkout-provision");

    let loopbackProxy: LoopbackTargetProxy | null = null;
    try {
    if (wantsFullmagProvision && !this.overrideTargetUrl) {
      const checkoutId = assignment.target_checkout || "master";
      const provMode =
        assignment.provision_mode === "rebuild" ? "rebuild" : "reuse_or_build";
      await ctx.updateStage("checkout_build", "running", {
        title: `Budowanie i start kontenera Fullmag (${checkoutId})`,
        summary: `Przygotowywanie grupy Docker Compose dla checkoutu '${checkoutId}'...`,
      });
      try {
        const provisioned = await ctx.provisionFullmagCheckout({
          checkoutId,
          targetCommit: assignment.requested_commit_sha ?? null,
          nodeId: assignment.requested_node_id ?? null,
          needsFrontend: true,
          mode: provMode,
          stageKey: "checkout_build",
        });
        targetUrl = provisioned.targetUrl.replace(/\/+$/, "");
        provisionedBackendApiUrl = provisioned.backendApiUrl
          ? provisioned.backendApiUrl.replace(/\/+$/, "")
          : null;
        resolvedCommitSha = provisioned.commitSha || null;
        resolvedCommitDate = provisioned.commitDate;
        provisionedCheckoutId = provisioned.checkoutId;
        ephemeralBackendContainer = provisioned.backendContainer;
        ephemeralDir = provisioned.ephemeralDir;
        ephemeralResultsDir = provisioned.resultsDir;
        ephemeralTempDir = provisioned.tempDir;
        attachedNetwork = provisioned.attachedNetwork;
        attachedContainer = provisioned.attachedContainer;
        provisionedLabel = `${provisioned.checkoutId}@${provisioned.commitSha.slice(0, 8)}`;
        await ctx.updateStage("checkout_build", "completed", {
          summary: provisioned.reusedRunningGroup
            ? `Użyto aktywnej grupy ${provisioned.composeProject} (${provisionedLabel})`
            : `Zbudowano i uruchomiono ${provisioned.composeProject} (${provisionedLabel})`,
          targetCommit: resolvedCommitSha,
          targetSoftwareVersion: provisionedLabel,
        });
      } catch (err) {
        const detail = err instanceof Error ? err.message : String(err);
        ctx.appendLog("checkout_build", `Niepowodzenie przygotowania kontenera: ${detail}`, "stderr");
        await ctx.updateStage("checkout_build", "failed", {
          summary: detail.slice(0, 240),
        });
        await ctx.updateStage("readiness", "skipped", {
          summary: "Pominięto po błędzie budowania kontenera celu.",
        });
        await ctx.updateStage("execution", "skipped", {
          summary: "Pominięto po błędzie budowania kontenera celu.",
        });
        await ctx.flushLogs();
        return {
          status: "failed",
          verdict: "infra_error",
          verifyArtifacts: true,
          message: `Błąd przygotowania kontenera Fullmag (${checkoutId}): ${detail}`,
        };
      }
    } else {
      ctx.appendLog(
        "checkout_build",
        `Środowisko '${assignment.environment.environment_id}' korzysta z działającego celu: ${targetUrl}`,
        "system",
      );
      await ctx.updateStage("checkout_build", "skipped", {
        summary: `Cel gotowy pod adresem ${targetUrl} (bez przebudowy checkoutu)`,
      });
    }

    // ── Stage 2: Target readiness & healthcheck ──
    await ctx.updateStage("readiness", "running", {
      summary: `Sprawdzanie dostępności ${targetUrl}...`,
    });
    ctx.appendLog("readiness", `Sprawdzanie gotowości celu HTTP pod adresem ${targetUrl}...`, "system");
    const targetKey = assignment.environment?.target_key || assignment.manifest?.target || "";
    const apiTargetUrl = provisionedBackendApiUrl ?? targetUrl;
    let scopeTracker: SessionScopeTracker | undefined;
    let attemptObserver: UiTargetObserverAdapter =
      this.explicitObserver ??
      selectUiTargetObserverAdapter({
        targetKey,
        apiBaseUrl: apiTargetUrl,
        overrideTargetUrl: this.overrideTargetUrl,
      });

    let appVersion =
      (await attemptObserver.readApplicationVersion(apiTargetUrl)) ??
      (apiTargetUrl !== targetUrl
        ? await attemptObserver.readApplicationVersion(targetUrl)
        : null);
    if (!appVersion && provisionedLabel) {
      // Allow a brief warmup window when Fullmag frontend/backend just came up.
      for (let attempt = 0; attempt < 15 && !appVersion && !ctx.signal.aborted; attempt += 1) {
        await new Promise((r) => setTimeout(r, 1000));
        appVersion =
          (await attemptObserver.readApplicationVersion(apiTargetUrl)) ??
          (apiTargetUrl !== targetUrl
            ? await attemptObserver.readApplicationVersion(targetUrl)
            : null);
      }
    }
    const effectiveSoftwareVersion = provisionedLabel
      ? `${provisionedLabel}${appVersion && !appVersion.startsWith("ui-target") ? ` (${appVersion})` : ""}`
      : appVersion;

    if (!effectiveSoftwareVersion) {
      ctx.appendLog(
        "readiness",
        `Cel pod adresem ${targetUrl} nie odpowiedział poprawnie na healthcheck.`,
        "stderr",
      );
      await ctx.updateStage("readiness", "failed", {
        summary: `Cel ${targetUrl} jest nieosiągalny`,
      });
      await ctx.updateStage("execution", "skipped", {
        summary: "Pominięto — cel UI nie przeszedł healthchecku.",
      });
      await cleanupEphemeralIfAllocated();
      await ctx.flushLogs();
      return {
        status: "failed",
        verdict: "infra_error",
        verifyArtifacts: true,
        message: `Cel UI pod adresem ${targetUrl} jest nieosiągalny.`,
      };
    }

    // Fetch live runtime build identity (`x-fullmag-build-identity` from /v2/platform/openapi.json)
    detectedBuildIdentity = await ctx.fetchFullmagBuildIdentity(apiTargetUrl);
    if (detectedBuildIdentity?.git_commit && !resolvedCommitSha) {
      resolvedCommitSha = detectedBuildIdentity.git_commit;
    }

    if (!this.explicitObserver && targetKey.startsWith("fullmag-") && assignment.manifest.ui_seed) {
      const checkoutLabel = String(assignment.target_checkout ?? "");
      const isActiveUserWorktree =
        assignment.requested_target_kind === "worktree" &&
        !checkoutLabel.startsWith("valid-slot-");
      try {
        scopeTracker = await seedControlRoomSession({
          apiBaseUrl: apiTargetUrl,
          attemptId: assignment.attempt_id,
          seed: assignment.manifest.ui_seed,
          packageDir: ctx.packageDir,
          isActiveUserWorktree,
          laneSpec: assignment.requested_solver_spec ?? null,
          allocatedGpuUuid: assignment.allocated_gpu?.uuid ?? null,
        });
        attemptObserver = selectUiTargetObserverAdapter({
          targetKey,
          apiBaseUrl: apiTargetUrl,
          overrideTargetUrl: this.overrideTargetUrl,
          scopeTracker,
        });
      } catch (seedErr) {
        const detail = seedErr instanceof Error ? seedErr.message : String(seedErr);
        ctx.appendLog("readiness", `Błąd seedowania sesji OpenAPI v2: ${detail}`, "stderr");
        await ctx.updateStage("readiness", "failed", { summary: detail.slice(0, 240) });
        await ctx.updateStage("execution", "skipped", {
          summary: "Pominięto po błędzie seedowania sesji UI.",
        });
        await cleanupEphemeralIfAllocated();
        await ctx.flushLogs();
        return {
          status: "failed",
          verdict: "infra_error",
          verifyArtifacts: true,
          message: `Błąd seedowania sesji OpenAPI v2: ${detail}`,
        };
      }
    }

    if (attemptObserver instanceof FullmagV2UiTargetObserverAdapter) {
      await attemptObserver.beforeScenario(apiTargetUrl);
    }

    const shouldWarmUpFrontend = !this.explicitObserver && targetKey.startsWith("fullmag-");
    if (shouldWarmUpFrontend) {
      ctx.appendLog(
        "readiness",
        `Rozgrzewanie frontendu Control Room (${targetUrl}/workspace) przed startem Playwright...`,
        "system",
      );
      await ctx.flushLogs();
      try {
        const executeWarmup = (warmupSignal: AbortSignal) =>
          warmUpFrontendRoute(targetUrl, {
            routes: ["/workspace", "/home"],
            timeoutMs: DEFAULT_FRONTEND_WARMUP_TIMEOUT_MS,
            progressIntervalMs: DEFAULT_FRONTEND_WARMUP_PROGRESS_INTERVAL_MS,
            signal: warmupSignal,
            onProgress: (elapsedMs, route) => {
              const sec = Math.max(1, Math.round(elapsedMs / 1000));
              ctx.appendLog(
                "readiness",
                `Trwa kompilacja / rozgrzewanie frontendu Control Room (${route})... (${sec} s)`,
                "system",
              );
              void ctx.flushLogs();
            },
          });
        const warmupResult = ctx.runWithWarmupBudget
          ? await ctx.runWithWarmupBudget(executeWarmup, DEFAULT_FRONTEND_WARMUP_TIMEOUT_MS)
          : await executeWarmup(ctx.signal);
        ctx.appendLog(
          "readiness",
          `Frontend Control Room gotowy: GET ${warmupResult.route} → HTTP ${warmupResult.status} (${(warmupResult.elapsedMs / 1000).toFixed(1)} s)`,
          "system",
        );
      } catch (warmupErr) {
        const detail = warmupErr instanceof Error ? warmupErr.message : String(warmupErr);
        const isWarmupTimeout =
          ctx.isTimedOut() ||
          (warmupErr instanceof Error &&
            (warmupErr.name === "TimeoutError" ||
              (warmupErr as { code?: unknown }).code === "FRONTEND_WARMUP_TIMED_OUT"));
        ctx.appendLog(
          "readiness",
          `Niepowodzenie rozgrzewania frontendu Control Room (${targetUrl}): ${detail}`,
          "stderr",
        );
        await cleanupEphemeralIfAllocated();
        await ctx.updateStage("readiness", ctx.isCancelled() ? "cancelled" : "failed", {
          summary: detail.slice(0, 240),
        });
        await ctx.updateStage("execution", "skipped", {
          summary: "Pominięto — frontend Control Room nie ukończył rozgrzewania.",
        });
        await ctx.flushLogs();
        return {
          status: ctx.isCancelled() ? "cancelled" : "failed",
          verdict: ctx.isCancelled()
            ? "cancelled"
            : isWarmupTimeout
              ? "timed_out"
              : "infra_error",
          verifyArtifacts: true,
          message: `Nie udało się rozgrzać frontendu Control Room (${targetUrl}): ${detail}`,
        };
      }
    }

    ctx.appendLog(
      "readiness",
      `Cel gotowy: ${targetUrl} · wykryta wersja oprogramowania: ${effectiveSoftwareVersion}`,
      "system",
    );
    await ctx.updateStage("readiness", "completed", {
      summary: `Gotowy (${effectiveSoftwareVersion})`,
      targetCommit: resolvedCommitSha,
      targetSoftwareVersion: effectiveSoftwareVersion,
    });

    // ── Stage 3: Playwright Chromium Execution with live logs & CDP screencast ──
    await ctx.updateStage("execution", "running", {
      summary: `Uruchamianie Playwright Chromium przeciwko ${targetUrl}...`,
    });
    const nodeModulesDir = findWorkspaceNodeModules();
    const playwrightCli = path.join(nodeModulesDir, "@playwright", "test", "cli.js");

    // Link immutable node_modules inside attempt workDir so `@testlab/playwright` resolves naturally.
    const localModulesLink = path.join(ctx.workDir, "node_modules");
    if (!existsSync(localModulesLink)) {
      symlinkSync(nodeModulesDir, localModulesLink, "dir");
    }

    const manifestJsonPath = path.join(ctx.workDir, "manifest.pinned.json");
    const observerLogPath = path.join(ctx.workDir, "observer_log.jsonl");
    const liveActionLogPath = path.join(ctx.workDir, "live-actions.jsonl");
    const liveFramePath = path.join(ctx.workDir, "live-frame.jpg");
    const liveReporterPath = path.join(ctx.workDir, "_testlab_live_reporter.mjs");
    const pwOutputDir = path.join(ctx.workDir, "pw-results");
    const pwReportPath = path.join(ctx.workDir, "pw-report.json");
    const pwConfigPath = path.join(ctx.workDir, "playwright.config.mjs");

    writeFileSync(manifestJsonPath, JSON.stringify(assignment.manifest, null, 2), "utf8");
    writeFileSync(observerLogPath, "", "utf8");
    writeFileSync(liveActionLogPath, "", "utf8");

    const liveReporterSource = `
import { appendFileSync } from "node:fs";
const outPath = ${JSON.stringify(liveActionLogPath)};
function emit(action, stream = "step", step = null) {
  try {
    appendFileSync(outPath, JSON.stringify({ step, action, stream, ts: new Date().toISOString() }) + "\\n", "utf8");
  } catch {}
}
export default class TestLabLiveReporter {
  onTestBegin(test) {
    emit("▶ Start testu Playwright: " + test.title, "system");
  }
  onStepBegin(_test, _result, step) {
    if (
      (step.category === "test.step" || step.category === "pw:api") &&
      !step.title.startsWith("cdpSession.") &&
      !step.title.includes("first().evaluate")
    ) {
      emit("  → [" + step.category + "] " + step.title, "step", step.title);
    }
  }
  onStepEnd(_test, _result, step) {
    if (step.error) {
      emit("  ✗ Błąd kroku [" + step.title + "]: " + (step.error.message || "").split("\\n")[0], "stderr", step.title);
    } else if (step.category === "test.step") {
      emit("  ✓ Zakończono krok " + step.title + " (" + step.duration + " ms)", "step", step.title);
    }
  }
  onTestEnd(test, result) {
    emit(
      (result.status === "passed" ? "✓" : "✗") + " Test " + test.title + " zakończony statusem: " + result.status + " (" + result.duration + " ms)",
      result.status === "passed" ? "system" : "stderr"
    );
  }
}
`.trimStart();
    writeFileSync(liveReporterPath, liveReporterSource, "utf8");

    // Start local 127.0.0.1 loopback HTTP+WS proxy when target is a Docker bridge IP so Next.js
    // `allowedDevOrigins` and Chromium Secure Context (`crypto.subtle`, WebGL, HMR, WS) work natively.
    loopbackProxy = await startLoopbackTargetProxy(targetUrl);
    const browserBaseUrl = loopbackProxy ? loopbackProxy.baseUrl : targetUrl;
    if (loopbackProxy) {
      ctx.appendLog(
        "execution",
        `Uruchomiono lokalny proxy loopback ${browserBaseUrl} → ${targetUrl} (Next.js allowedDevOrigins + Chromium Secure Context).`,
        "system",
      );
    }

    const webglProfile: WebGlProfile = assignment.manifest.webgl_profile ?? "swiftshader";
    const configSource = buildPlaywrightConfigSource({
      packageDir: ctx.packageDir,
      timeoutMs: assignment.timeout_s * 1000,
      pwOutputDir,
      pwReportPath,
      liveReporterPath,
      browserBaseUrl,
      webglProfile,
    });
    writeFileSync(pwConfigPath, configSource, "utf8");

    const sessionId = assignment.attempt_id;
    ctx.appendLog(
      "execution",
      `Uruchamianie Playwright Chromium (test=${assignment.scenario_id}, baseURL=${targetUrl}, zakres=${assignment.ui_scope})...`,
      "system",
    );
    try {
      await ctx.emitEvent({
        event_type: "ui.playwright_started",
        message: `Uruchomiono Playwright Chromium dla ${assignment.version_id} przeciwko ${targetUrl} (zakres=${assignment.ui_scope}).`,
        payload: {
          target_url: targetUrl,
          ui_scope: assignment.ui_scope,
          session_id: sessionId,
          target_software_version: effectiveSoftwareVersion,
        },
      });
    } catch (evtErr) {
      const detail = evtErr instanceof Error ? evtErr.message : String(evtErr);
      ctx.appendLog(
        "execution",
        `[WARN] Nie udało się wysłać zdarzenia ui.playwright_started (kontynuuję test): ${detail}`,
        "system",
      );
    }

    // Stripped environment: never expose TESTLAB_WORKER_TOKEN or portal credentials to spec code.
    const childEnv: NodeJS.ProcessEnv = {
      PATH: process.env.PATH ?? "/usr/local/bin:/usr/bin:/bin",
      HOME: ctx.workDir,
      TMPDIR: ctx.workDir,
      NODE_PATH: nodeModulesDir,
      PLAYWRIGHT_BROWSERS_PATH: process.env.PLAYWRIGHT_BROWSERS_PATH ?? "/ms-playwright",
      TESTLAB_MANIFEST_JSON_PATH: manifestJsonPath,
      TESTLAB_OBSERVER_LOG_PATH: observerLogPath,
      TESTLAB_LIVE_FRAME_PATH: liveFramePath,
      TESTLAB_LIVE_ACTION_LOG_PATH: liveActionLogPath,
      TESTLAB_BROWSER_SESSION_ID: sessionId,
      TESTLAB_ATTEMPT_ID: assignment.attempt_id,
      TESTLAB_TARGET_OBSERVER_URL: apiTargetUrl,
      TESTLAB_WEBGL_PROFILE: webglProfile,
      TESTLAB_ASSERTION_TIMEOUT_MS: String(Math.min(15_000, assignment.timeout_s * 500)),
      TESTLAB_SCENARIO_TIMEOUT_MS: String(assignment.timeout_s * 1000),
      ...(assignment.allocated_gpu?.model
        ? { TESTLAB_ALLOCATED_GPU_MODEL: assignment.allocated_gpu.model }
        : {}),
      ...(ephemeralDir ? { TESTLAB_FULLMAG_EPHEMERAL_DIR: ephemeralDir } : {}),
      ...(ephemeralResultsDir ? { TESTLAB_FULLMAG_RESULTS_DIR: ephemeralResultsDir } : {}),
      ...(ephemeralTempDir ? { TESTLAB_FULLMAG_TEMP_DIR: ephemeralTempDir } : {}),
    };

    const stdoutChunks: Buffer[] = [];
    const stderrChunks: Buffer[] = [];
    let stdoutPartial = "";
    let stderrPartial = "";
    let actionLogOffset = 0;
    let lastFrameMtimeMs = 0;

    const drainLiveActions = () => {
      try {
        if (!existsSync(liveActionLogPath)) return;
        const st = statSync(liveActionLogPath);
        if (st.size <= actionLogOffset) return;
        const raw = readFileSync(liveActionLogPath, "utf8");
        const slice = raw.slice(actionLogOffset);
        actionLogOffset = raw.length;
        for (const line of slice.split(/\r?\n/)) {
          const trimmed = line.trim();
          if (!trimmed) continue;
          try {
            const evt = JSON.parse(trimmed) as { action?: string; stream?: "step" | "system" | "stderr" };
            if (evt.action) {
              ctx.appendLog("execution", evt.action, evt.stream ?? "step");
            }
          } catch {
            ctx.appendLog("execution", trimmed, "step");
          }
        }
      } catch {
        // Ignore transient concurrent read.
      }
    };

    let pushingFrame = false;
    const pollLiveFrame = () => {
      if (pushingFrame || !existsSync(liveFramePath)) return;
      try {
        const st = statSync(liveFramePath);
        if (st.mtimeMs <= lastFrameMtimeMs || st.size === 0) return;
        lastFrameMtimeMs = st.mtimeMs;
        const imgBuf = readFileSync(liveFramePath);
        let meta: {
          url?: string | null;
          active_step?: string | null;
          active_action?: string | null;
          width?: number | null;
          height?: number | null;
          captured_at?: string;
        } = {};
        const metaPath = `${liveFramePath}.meta.json`;
        if (existsSync(metaPath)) {
          try {
            meta = JSON.parse(readFileSync(metaPath, "utf8")) as typeof meta;
          } catch {
            // Ignore partial meta read.
          }
        }
        pushingFrame = true;
        void ctx
          .pushLiveFrame({
            contentBase64: imgBuf.toString("base64"),
            mimeType: "image/jpeg",
            width: meta.width ?? 1920,
            height: meta.height ?? 1080,
            url: meta.url ?? targetUrl,
            activeStep: meta.active_step ?? null,
            activeAction: meta.active_action ?? null,
            capturedAt: meta.captured_at,
          })
          .finally(() => {
            pushingFrame = false;
          });
      } catch {
        // Ignore transient frame race.
      }
    };

    const livePollTimer = setInterval(() => {
      drainLiveActions();
      pollLiveFrame();
    }, 200);
    livePollTimer.unref();

    let exitCode: number | null = null;
    try {
      exitCode = await new Promise<number | null>((resolve, reject) => {
        const spawnCmd = this.playwrightCommandOverride?.command ?? process.execPath;
        const spawnArgs = this.playwrightCommandOverride?.args ?? [
          playwrightCli,
          "test",
          "--config",
          pwConfigPath,
        ];
        const child = spawn(
          spawnCmd,
          [...spawnArgs],
          {
            cwd: ctx.workDir,
            env: childEnv,
            detached: process.platform !== "win32",
            stdio: ["ignore", "pipe", "pipe"],
          },
        );

        child.stdout?.on("data", (chunk: Buffer) => {
          stdoutChunks.push(chunk);
          stdoutPartial += chunk.toString("utf8");
          const lines = stdoutPartial.split(/\r?\n/);
          stdoutPartial = lines.pop() ?? "";
          for (const l of lines) {
            if (l.trim()) ctx.appendLog("execution", l, "stdout");
          }
        });
        child.stderr?.on("data", (chunk: Buffer) => {
          stderrChunks.push(chunk);
          stderrPartial += chunk.toString("utf8");
          const lines = stderrPartial.split(/\r?\n/);
          stderrPartial = lines.pop() ?? "";
          for (const l of lines) {
            if (l.trim()) ctx.appendLog("execution", l, "stderr");
          }
        });

        const onAbort = () => {
          killProcessGroup(child.pid, "SIGTERM");
          const forceKill = setTimeout(() => killProcessGroup(child.pid, "SIGKILL"), 2500);
          forceKill.unref();
        };

        if (ctx.signal.aborted) {
          onAbort();
        } else {
          ctx.signal.addEventListener("abort", onAbort, { once: true });
        }

        child.on("error", (err) => {
          ctx.signal.removeEventListener("abort", onAbort);
          reject(err);
        });

        child.on("close", (code) => {
          ctx.signal.removeEventListener("abort", onAbort);
          resolve(code);
        });
      });
    } finally {
      clearInterval(livePollTimer);
      if (stdoutPartial.trim()) ctx.appendLog("execution", stdoutPartial, "stdout");
      if (stderrPartial.trim()) ctx.appendLog("execution", stderrPartial, "stderr");
      drainLiveActions();
      pollLiveFrame();
      if (loopbackProxy) {
        const proxyToClose = loopbackProxy;
        loopbackProxy = null;
        await proxyToClose.close().catch(() => {});
      }
      // Defer cleanupEphemeralIfAllocated() until after interface_and_solver
      // calls attemptObserver.resolveSolverExecutionLink() against the slot
      // backend; the outer finally block guarantees cleanup on every exit path.
      await ctx.flushLogs();
    }

    if (existsSync(liveFramePath)) {
      try {
        await ctx.uploadFile("final-viewport.jpg", liveFramePath, "image/jpeg", "observer");
      } catch {
        // Best-effort final viewport snapshot upload.
      }
    }

    await ctx.uploadArtifact(
      "stdout.log",
      Buffer.concat(stdoutChunks),
      "text/plain; charset=utf-8",
      "worker",
    );
    await ctx.uploadArtifact(
      "stderr.log",
      Buffer.concat(stderrChunks),
      "text/plain; charset=utf-8",
      "worker",
    );

    if (existsSync(pwReportPath)) {
      await ctx.uploadFile("playwright-report.json", pwReportPath, "application/json; charset=utf-8", "observer");
    }

    // Collect trace.zip, compressed recording.webm, GuardianSuite reports/heatmaps, and failure screenshots
    const collectedGuardian = await collectPlaywrightOutputArtifactsAndGuardianVerdict({
      pwOutputDir,
      pwReportPath,
      exitCode,
      uploadFile: ctx.uploadFile,
      uploadArtifact: ctx.uploadArtifact,
      appendLog: ctx.appendLog,
      signal: ctx.signal,
      skipVideoCompression: ctx.isCancelled() || ctx.isTimedOut(),
    });
    const {
      traceArtifactPath,
      traceArtifactSha,
      videoArtifactPath,
      guardianSummary,
      visualHygiene,
      functionalVerdict,
      onlyGuardianSoftCheckFailed,
    } = collectedGuardian;

    // Parse trusted observer log produced by @testlab/playwright `lab.check(...)`
    const observerRaw = existsSync(observerLogPath) ? readFileSync(observerLogPath, "utf8") : "";
    await ctx.uploadArtifact(
      "observer_log.jsonl",
      observerRaw,
      "application/x-ndjson; charset=utf-8",
      "observer",
    );

    const evidence: Omit<AttemptEvidenceRecord, "evidence_id" | "attempt_id">[] = [];
    for (const line of observerRaw.split(/\r?\n/)) {
      const trimmed = line.trim();
      if (!trimmed) continue;
      try {
        const parsed = JSON.parse(trimmed) as Omit<
          AttemptEvidenceRecord,
          "evidence_id" | "attempt_id"
        >;
        evidence.push({
          ...parsed,
          artifact_path: parsed.artifact_path ?? traceArtifactPath,
          artifact_sha256: parsed.artifact_sha256 ?? traceArtifactSha,
        });
      } catch {
        // Ignore corrupted observer line.
      }
    }

    // For `interface_and_solver`, independently read solver execution proof & telemetry from target observer.
    let targetExecutionId: string | null = null;
    let solverCompleted = false;
    let solverDurationMs: number | null = null;
    let resolvedProfile: string = assignment.requested_profile;
    let resolvedLane: ExecutionLane | null = null;
    let resolvedSolverSpec: ResolvedSolverSpec | null = null;
    let confirmedGpuUuid: string | null = null;
    let confirmedGpuModel: string | null = null;
    let femGpuReceipt: FemGpuExecutionReceiptV1 | null = null;
    let fdmGpuReceipt: FdmGpuExecutionReceiptV2 | null = null;
    let telemetrySummary: Omit<AttemptTelemetrySummary, "attempt_id" | "recorded_at"> | null = null;

    if (assignment.ui_scope === "interface_and_solver" && !ctx.isCancelled() && !ctx.isTimedOut()) {
      const linked = await attemptObserver.resolveSolverExecutionLink(assignment, sessionId);
      targetExecutionId = linked.targetExecutionId;
      solverCompleted = linked.status === "completed" && Boolean(targetExecutionId);
      solverDurationMs = linked.solverDurationMs;
      if (linked.resolvedProfile) {
        resolvedProfile = linked.resolvedProfile;
      }
      resolvedLane = linked.resolvedLane ?? null;
      resolvedSolverSpec = linked.resolvedSolverSpec ?? null;
      confirmedGpuUuid = linked.confirmedGpuUuid ?? null;
      confirmedGpuModel = linked.confirmedGpuModel ?? null;
      femGpuReceipt = linked.femGpuReceipt ?? null;
      fdmGpuReceipt = linked.fdmGpuReceipt ?? null;
      if (targetExecutionId) {
        await ctx.setTargetExecutionId(targetExecutionId);
      }
      if (linked.resultSummary) {
        await ctx.uploadArtifact(
          "result_summary.json",
          JSON.stringify(linked.resultSummary, null, 2),
          "application/json; charset=utf-8",
          "observer",
        );
      }
      if (linked.telemetryJsonl) {
        await ctx.uploadArtifact(
          "telemetry.jsonl",
          linked.telemetryJsonl,
          "application/x-ndjson; charset=utf-8",
          "observer",
        );
      }
      telemetrySummary = linked.telemetrySummary;
    }

    // Release ephemeral test directory and detach slot network now that observer queries are done.
    await cleanupEphemeralIfAllocated();

    try {
      await ctx.emitEvent({
        level: exitCode === 0 ? "info" : "warn",
        event_type: "ui.playwright_finished",
        message: `Zakończono Playwright Chromium (exit=${String(exitCode)}, zaobserwowanych asercji=${evidence.length}, trace=${traceArtifactPath ? "tak" : "nie"}, wideo=${videoArtifactPath ? "tak" : "nie"}, target_execution_id=${targetExecutionId ?? "brak"}).`,
        payload: {
          exit_code: exitCode,
          observed_assertions: evidence.map((e) => ({ id: e.assertion_id, passed: e.passed })),
          trace_artifact: traceArtifactPath,
          video_artifact: videoArtifactPath,
          target_execution_id: targetExecutionId,
        },
      });
    } catch (evtErr) {
      const detail = evtErr instanceof Error ? evtErr.message : String(evtErr);
      ctx.appendLog(
        "execution",
        `[WARN] Nie udało się wysłać zdarzenia ui.playwright_finished (kontynuuję raportowanie wyniku): ${detail}`,
        "system",
      );
    }

    const ok = exitCode === 0;
    const executionSucceeded = ok || onlyGuardianSoftCheckFailed;
    try {
      await ctx.updateStage(
        "execution",
        ctx.isCancelled() ? "cancelled" : executionSucceeded ? "completed" : "failed",
        {
          summary: ctx.isCancelled()
            ? "Anulowano przez operatora"
            : ok
              ? `Playwright zakończony sukcesem (${evidence.length} zaobserwowanych asercji, visual_hygiene=${visualHygiene})`
              : onlyGuardianSoftCheckFailed
                ? `Kroki funkcjonalne UI ukończone; GuardianSuite zgłosił naruszenia wizualne (visual_hygiene=${visualHygiene})`
                : `Playwright zakończony błędem (exit=${String(exitCode)})`,
        },
      );
    } catch (stageErr) {
      const detail = stageErr instanceof Error ? stageErr.message : String(stageErr);
      ctx.appendLog(
        "execution",
        `[WARN] Nie udało się zaktualizować końcowego statusu etapu execution (kontynuuję finalizację próby): ${detail}`,
        "system",
      );
    }

    if (ctx.isCancelled()) {
      return {
        status: "cancelled",
        verdict: "cancelled",
        verifyArtifacts: true,
        targetSoftwareVersion: effectiveSoftwareVersion ?? undefined,
        targetExecutionId,
        evidence,
        telemetry: telemetrySummary,
        functionalVerdict: "incomplete",
        visualHygiene,
        guardianSummary,
        message: "Wykonanie UI zostało anulowane przez operatora.",
      };
    }

    if (ctx.isTimedOut()) {
      return {
        status: "failed",
        verdict: "timed_out",
        verifyArtifacts: true,
        targetConfirmedStopped: true,
        targetSoftwareVersion: effectiveSoftwareVersion ?? undefined,
        targetExecutionId,
        evidence,
        telemetry: telemetrySummary,
        functionalVerdict: "incomplete",
        visualHygiene,
        guardianSummary,
        message: `Przekroczono limit czasu ${assignment.timeout_s} s dla scenario.spec.ts.`,
      };
    }

    return {
      status: executionSucceeded ? "completed" : "failed",
      verifyArtifacts: true,
      solverCompleted,
      resolvedProfile,
      resolvedLane,
      resolvedSolverSpec,
      confirmedGpuUuid,
      confirmedGpuModel,
      femGpuReceipt,
      fdmGpuReceipt,
      targetSoftwareVersion: effectiveSoftwareVersion ?? undefined,
      // Report checkout Git SHA separately from binary buildIdentity.git_commit so Hub can detect BINARY_COMMIT_MISMATCH.
      executedCommitSha: resolvedCommitSha ?? detectedBuildIdentity?.git_commit ?? null,
      executedCommitDate: resolvedCommitDate,
      buildIdentity: detectedBuildIdentity,
      targetExecutionId,
      solverDurationMs,
      evidence,
      telemetry: telemetrySummary,
      functionalVerdict,
      visualHygiene,
      guardianSummary,
      message: ok
        ? `Zakończono test UI (${assignment.ui_scope}, visual_hygiene=${visualHygiene}); ślad trace.zip i obserwacje przekazano do weryfikatora portalu.`
        : onlyGuardianSoftCheckFailed
          ? `Test funkcjonalny UI ukończony, lecz GuardianSuite zgłosił defekty wizualne (visual_hygiene=${visualHygiene}).`
          : `Test Playwright zakończył się błędem (kod wyjścia ${String(exitCode)}).`,
    };
    } finally {
      if (loopbackProxy) {
        const proxyToClose = loopbackProxy;
        loopbackProxy = null;
        await proxyToClose.close().catch(() => {});
      }
      await cleanupEphemeralIfAllocated();
    }
  }
}

export function createUiWorkerClient(baseUrl: string, workerToken?: string): WorkerProtocolClient {
  return new WorkerProtocolClient({ baseUrl, workerToken });
}

export function createUiRunnerLoop(options: {
  readonly baseUrl: string;
  readonly workerId: string;
  readonly workerToken?: string;
  readonly environmentIds?: readonly string[];
  readonly pollIntervalMs?: number;
  readonly overrideTargetUrl?: string;
  readonly observer?: UiTargetObserverAdapter;
  readonly browserMutex?: UiWorkerBrowserMutex;
}): WorkerRunnerLoop {
  const client = createUiWorkerClient(options.baseUrl, options.workerToken);
  const executor = new PlaywrightUiExecutor({
    observer: options.observer,
    overrideTargetUrl: options.overrideTargetUrl,
  });
  const mutex = options.browserMutex;
  return new WorkerRunnerLoop({
    client,
    workerId: options.workerId,
    workerType: "runner-ui",
    supportedModes: ["ui"],
    capabilities: ["chromium", "playwright", "trace-zip", "solver-evidence-read", "contract-v1"],
    environmentIds: options.environmentIds,
    pollIntervalMs: options.pollIntervalMs,
    canClaim: mutex ? () => !mutex.isBusy : undefined,
    executor: async (ctx) => {
      const release = mutex ? await mutex.acquire() : null;
      try {
        return await executor.executeAttempt(ctx);
      } finally {
        release?.();
      }
    },
  });
}

export const UI_WORKER_DEFAULTS = {
  worker_type: "runner-ui" as const,
  supported_modes: ["ui"] as const,
  entrypoint: "scenario.spec.ts" as const,
};

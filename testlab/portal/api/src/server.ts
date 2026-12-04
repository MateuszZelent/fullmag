import { existsSync, readFileSync, statSync } from "node:fs";
import http, { type IncomingMessage, type ServerResponse } from "node:http";
import path from "node:path";

import type {
  ReferenceArtifactInput,
  ScenarioDraftInput,
  WorkerArtifactUploadRequest,
  WorkerClaimRequest,
  WorkerCompleteAttemptRequest,
  WorkerEventBatchRequest,
  WorkerHeartbeatRequest,
  WorkerRegisterInput,
} from "@testlab/contracts";
import {
  TestLabError,
  TestLabStore,
  ValidationError,
  type EnqueueRunInput,
} from "@testlab/orchestration";

export interface PortalServerOptions {
  readonly store: TestLabStore;
  readonly webDistDir?: string | null;
  readonly workerToken?: string | null;
  readonly serverStartedAt?: string;
}

const MAX_BODY_BYTES = 2 * 1024 * 1024;
const MAX_ARTIFACT_BODY_BYTES = 24 * 1024 * 1024;

const MIME_TYPES: Record<string, string> = {
  ".html": "text/html; charset=utf-8",
  ".js": "application/javascript; charset=utf-8",
  ".mjs": "application/javascript; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".json": "application/json; charset=utf-8",
  ".svg": "image/svg+xml",
  ".png": "image/png",
  ".ico": "image/x-icon",
  ".woff2": "font/woff2",
  ".woff": "font/woff",
  ".ttf": "font/ttf",
  ".txt": "text/plain; charset=utf-8",
  ".yaml": "application/yaml; charset=utf-8",
};

function sendJson(res: ServerResponse, statusCode: number, body: unknown): void {
  const payload = JSON.stringify(body);
  res.writeHead(statusCode, {
    "Content-Type": "application/json; charset=utf-8",
    "Content-Length": Buffer.byteLength(payload),
    "Cache-Control": "no-store",
    "X-Content-Type-Options": "nosniff",
  });
  res.end(payload);
}

function sendNoContent(res: ServerResponse): void {
  res.writeHead(204, {
    "Cache-Control": "no-store",
    "X-Content-Type-Options": "nosniff",
  });
  res.end();
}

async function readJsonBody<T>(req: IncomingMessage, maxBytes = MAX_BODY_BYTES): Promise<T> {
  const chunks: Buffer[] = [];
  let totalBytes = 0;

  for await (const chunk of req) {
    const buf = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk);
    totalBytes += buf.length;
    if (totalBytes > maxBytes) {
      throw new TestLabError(
        413,
        "PAYLOAD_TOO_LARGE",
        `Rozmiar żądania przekracza limit ${Math.round(maxBytes / (1024 * 1024))} MiB.`,
      );
    }
    chunks.push(buf);
  }

  const raw = Buffer.concat(chunks).toString("utf8").trim();
  if (!raw) {
    return {} as T;
  }

  try {
    return JSON.parse(raw) as T;
  } catch {
    throw new ValidationError("Nieprawidłowy JSON w treści żądania.");
  }
}

function readHeaderString(req: IncomingMessage, name: string): string | null {
  const value = req.headers[name.toLowerCase()];
  if (typeof value === "string" && value.trim().length > 0) {
    return value.trim();
  }
  return null;
}

function serveStaticFile(
  res: ServerResponse,
  webRoot: string,
  pathname: string,
): boolean {
  const resolvedRoot = path.resolve(webRoot);
  if (!existsSync(resolvedRoot)) {
    return false;
  }

  const normalized = pathname === "/" ? "/index.html" : pathname;
  let candidate = path.resolve(resolvedRoot, `.${normalized}`);

  if (candidate !== resolvedRoot && !candidate.startsWith(`${resolvedRoot}${path.sep}`)) {
    return false;
  }

  if (!existsSync(candidate) || statSync(candidate).isDirectory()) {
    // SPA fallback for client-side routes without file extension.
    if (!path.extname(normalized)) {
      candidate = path.join(resolvedRoot, "index.html");
    } else {
      return false;
    }
  }

  if (!existsSync(candidate)) {
    return false;
  }

  const ext = path.extname(candidate).toLowerCase();
  const contentType = MIME_TYPES[ext] ?? "application/octet-stream";
  const content = readFileSync(candidate);
  const cacheControl =
    normalized.startsWith("/assets/") || normalized.startsWith("/fonts/")
      ? "public, max-age=31536000, immutable"
      : "no-cache";

  res.writeHead(200, {
    "Content-Type": contentType,
    "Content-Length": content.length,
    "Cache-Control": cacheControl,
    "X-Content-Type-Options": "nosniff",
    "X-Frame-Options": "SAMEORIGIN",
    "Referrer-Policy": "same-origin",
  });
  res.end(content);
  return true;
}

export function createPortalServer(options: PortalServerOptions): http.Server {
  const { store, webDistDir = null, workerToken = null } = options;
  const serverStartedAt = options.serverStartedAt ?? new Date().toISOString();

  const checkWorkerAuth = (req: IncomingMessage): void => {
    if (!workerToken) return;
    const auth = readHeaderString(req, "authorization");
    if (auth !== `Bearer ${workerToken}`) {
      throw new TestLabError(
        401,
        "WORKER_UNAUTHORIZED",
        "Brak poprawnego poświadczenia wykonawcy.",
      );
    }
  };

  return http.createServer((req, res) => {
    void (async () => {
      try {
        const method = (req.method ?? "GET").toUpperCase();
        const url = new URL(req.url ?? "/", "http://localhost");
        const pathname = decodeURIComponent(url.pathname);

        // API routes
        if (pathname.startsWith("/api/")) {
          if (method === "GET" && pathname === "/api/health") {
            sendJson(res, 200, {
              status: "ok",
              service: "testlab-portal",
              schema_version: "testlab/v1",
              started_at: serverStartedAt,
            });
            return;
          }

          if (method === "GET" && pathname === "/api/status") {
            sendJson(res, 200, store.getStatusSnapshot(serverStartedAt));
            return;
          }

          if (method === "GET" && pathname === "/api/environments") {
            sendJson(res, 200, { environments: store.listEnvironments() });
            return;
          }

          if (method === "GET" && pathname === "/api/events") {
            const limitParam = Number(url.searchParams.get("limit") ?? "50");
            const limit = Number.isFinite(limitParam) ? limitParam : 50;
            sendJson(res, 200, { events: store.listRecentEvents(limit) });
            return;
          }

          // Scenarios & drafts
          if (method === "GET" && pathname === "/api/scenarios") {
            const scenarios = store.listScenarios({
              mode: url.searchParams.get("mode"),
              status: url.searchParams.get("status"),
              q: url.searchParams.get("q"),
            });
            sendJson(res, 200, { scenarios });
            return;
          }

          if (method === "POST" && pathname === "/api/scenarios") {
            const body = await readJsonBody<ScenarioDraftInput>(req);
            const idemKey = readHeaderString(req, "idempotency-key");
            const scenario = store.createScenarioDraft(body, idemKey);
            sendJson(res, 201, { scenario });
            return;
          }

          const scenarioMatch = pathname.match(/^\/api\/scenarios\/([^/]+)$/);
          if (method === "GET" && scenarioMatch) {
            const scenario = store.getScenario(scenarioMatch[1]!);
            if (!scenario) {
              sendJson(res, 404, { error: "Nie znaleziono scenariusza.", code: "NOT_FOUND" });
              return;
            }
            sendJson(res, 200, { scenario });
            return;
          }

          const scenarioVersionsMatch = pathname.match(/^\/api\/scenarios\/([^/]+)\/versions$/);
          if (method === "POST" && scenarioVersionsMatch) {
            const body = await readJsonBody<Omit<ScenarioDraftInput, "scenario_id">>(req);
            const idemKey = readHeaderString(req, "idempotency-key");
            const { scenario, version, reused } = store.createScenarioVersion(
              scenarioVersionsMatch[1]!,
              body,
              idemKey,
            );
            sendJson(res, reused ? 200 : 201, { scenario, version, reused });
            return;
          }

          const versionMatch = pathname.match(/^\/api\/versions\/([^/]+)$/);
          if (method === "GET" && versionMatch) {
            const version = store.getVersion(versionMatch[1]!);
            if (!version) {
              sendJson(res, 404, { error: "Nie znaleziono wersji scenariusza.", code: "NOT_FOUND" });
              return;
            }
            sendJson(res, 200, { version });
            return;
          }

          const versionPkgMatch = pathname.match(/^\/api\/versions\/([^/]+)\/package$/);
          if (method === "GET" && versionPkgMatch) {
            const version = store.getVersion(versionPkgMatch[1]!);
            if (!version) {
              sendJson(res, 404, { error: "Nie znaleziono wersji scenariusza.", code: "NOT_FOUND" });
              return;
            }
            const pkg = store.readPackageBundle(version.package_sha256);
            if (!pkg) {
              sendJson(res, 404, { error: "Nie znaleziono pakietu wersji.", code: "NOT_FOUND" });
              return;
            }
            sendJson(res, 200, { package: pkg });
            return;
          }

          // Reference artifacts
          if (method === "GET" && pathname === "/api/references") {
            sendJson(res, 200, { references: store.listReferenceArtifacts() });
            return;
          }

          if (method === "POST" && pathname === "/api/references") {
            const body = await readJsonBody<ReferenceArtifactInput>(req);
            const reference = store.registerReferenceArtifact(body);
            sendJson(res, 201, { reference });
            return;
          }

          const refMatch = pathname.match(/^\/api\/references\/([^/]+)$/);
          if (method === "GET" && refMatch) {
            const reference = store.getReferenceArtifact(refMatch[1]!);
            if (!reference) {
              sendJson(res, 404, { error: "Nie znaleziono wzorca referencyjnego.", code: "NOT_FOUND" });
              return;
            }
            sendJson(res, 200, { reference });
            return;
          }

          // Attempt artifacts & certified result.json
          const attemptResultMatch = pathname.match(/^\/api\/attempts\/([^/]+)\/result$/);
          if (method === "GET" && attemptResultMatch) {
            const result = store.getAttemptResult(attemptResultMatch[1]!);
            if (!result) {
              sendJson(res, 404, { error: "Brak zatwierdzonego wyniku dla próby.", code: "NOT_FOUND" });
              return;
            }
            sendJson(res, 200, { result });
            return;
          }

          const attemptArtifactsListMatch = pathname.match(/^\/api\/attempts\/([^/]+)\/artifacts$/);
          if (method === "GET" && attemptArtifactsListMatch) {
            sendJson(res, 200, {
              artifacts: store.listAttemptArtifacts(attemptArtifactsListMatch[1]!),
            });
            return;
          }

          const attemptArtifactFileMatch = pathname.match(/^\/api\/attempts\/([^/]+)\/artifacts\/(.+)$/);
          if (method === "GET" && attemptArtifactFileMatch) {
            const file = store.readAttemptArtifactFile(
              attemptArtifactFileMatch[1]!,
              attemptArtifactFileMatch[2]!,
            );
            if (!file) {
              sendJson(res, 404, { error: "Nie znaleziono artefaktu próby.", code: "NOT_FOUND" });
              return;
            }
            res.writeHead(200, {
              "Content-Type": file.record.content_type,
              "Content-Length": file.content.length,
              "Cache-Control": "no-store",
              "X-Content-Type-Options": "nosniff",
              ETag: `"${file.record.sha256}"`,
            });
            res.end(file.content);
            return;
          }

          // Queue & runs
          if (method === "GET" && pathname === "/api/runs") {
            const runs = store.listRuns({
              mode: url.searchParams.get("mode"),
              status: url.searchParams.get("status"),
            });
            sendJson(res, 200, { runs });
            return;
          }

          if (method === "POST" && pathname === "/api/runs") {
            const body = await readJsonBody<EnqueueRunInput>(req);
            const idemKey = readHeaderString(req, "idempotency-key") ?? body.idempotency_key ?? null;
            const { run, reused } = store.enqueueRun({
              ...body,
              idempotency_key: idemKey,
            });
            sendJson(res, reused ? 200 : 202, {
              lab_run_id: run.lab_run_id,
              attempt_id: run.attempts[0]?.attempt_id ?? null,
              reused,
              run,
            });
            return;
          }

          const runMatch = pathname.match(/^\/api\/runs\/([^/]+)$/);
          if (method === "GET" && runMatch) {
            const run = store.getRun(runMatch[1]!);
            if (!run) {
              sendJson(res, 404, { error: "Nie znaleziono uruchomienia.", code: "NOT_FOUND" });
              return;
            }
            sendJson(res, 200, { run });
            return;
          }

          const runEventsMatch = pathname.match(/^\/api\/runs\/([^/]+)\/events$/);
          if (method === "GET" && runEventsMatch) {
            const run = store.getRun(runEventsMatch[1]!);
            if (!run) {
              sendJson(res, 404, { error: "Nie znaleziono uruchomienia.", code: "NOT_FOUND" });
              return;
            }
            sendJson(res, 200, { events: store.getRunEvents(runEventsMatch[1]!) });
            return;
          }

          const runCancelMatch = pathname.match(/^\/api\/runs\/([^/]+)\/cancel$/);
          if (method === "POST" && runCancelMatch) {
            const body = await readJsonBody<{ requested_by?: string }>(req);
            const run = store.cancelRun(runCancelMatch[1]!, body.requested_by);
            sendJson(res, 200, { run });
            return;
          }

          // Shared worker dispatch protocol
          if (method === "GET" && pathname === "/api/workers") {
            sendJson(res, 200, { workers: store.listWorkers() });
            return;
          }

          if (method === "POST" && pathname === "/api/workers/register") {
            checkWorkerAuth(req);
            const body = await readJsonBody<WorkerRegisterInput>(req);
            const worker = store.registerWorker(body);
            sendJson(res, 200, { worker });
            return;
          }

          if (method === "POST" && pathname === "/api/workers/claim") {
            checkWorkerAuth(req);
            const body = await readJsonBody<WorkerClaimRequest>(req);
            const assignment = store.claimNextAttempt(body);
            if (!assignment) {
              sendNoContent(res);
              return;
            }
            sendJson(res, 200, { assignment });
            return;
          }

          const heartbeatMatch = pathname.match(/^\/api\/workers\/attempts\/([^/]+)\/heartbeat$/);
          if (method === "POST" && heartbeatMatch) {
            checkWorkerAuth(req);
            const body = await readJsonBody<WorkerHeartbeatRequest>(req);
            const attempt = store.heartbeatAttempt(heartbeatMatch[1]!, body);
            sendJson(res, 200, {
              attempt,
              cancel_requested: attempt.cancel_requested,
              cancel_requested_at: attempt.cancel_requested_at,
            });
            return;
          }

          const workerEventsMatch = pathname.match(/^\/api\/workers\/attempts\/([^/]+)\/events$/);
          if (method === "POST" && workerEventsMatch) {
            checkWorkerAuth(req);
            const body = await readJsonBody<WorkerEventBatchRequest>(req);
            const events = store.appendAttemptEvents(workerEventsMatch[1]!, body);
            sendJson(res, 200, { events });
            return;
          }

          const workerPackageMatch = pathname.match(/^\/api\/workers\/packages\/([a-f0-9]{64})$/);
          if (method === "GET" && workerPackageMatch) {
            checkWorkerAuth(req);
            const pkg = store.readPackageBundle(workerPackageMatch[1]!);
            if (!pkg) {
              sendJson(res, 404, { error: "Nie znaleziono pakietu testowego.", code: "NOT_FOUND" });
              return;
            }
            sendJson(res, 200, { package: pkg });
            return;
          }

          const workerArtifactsMatch = pathname.match(/^\/api\/workers\/attempts\/([^/]+)\/artifacts$/);
          if (method === "POST" && workerArtifactsMatch) {
            checkWorkerAuth(req);
            const body = await readJsonBody<WorkerArtifactUploadRequest>(
              req,
              MAX_ARTIFACT_BODY_BYTES,
            );
            const artifact = store.uploadAttemptArtifact(workerArtifactsMatch[1]!, body);
            sendJson(res, 201, { artifact });
            return;
          }

          const completeMatch = pathname.match(/^\/api\/workers\/attempts\/([^/]+)\/complete$/);
          if (method === "POST" && completeMatch) {
            checkWorkerAuth(req);
            const body = await readJsonBody<WorkerCompleteAttemptRequest>(req);
            const run = store.completeAttempt(completeMatch[1]!, body);
            sendJson(res, 200, { run });
            return;
          }

          sendJson(res, 404, {
            error: `Nieznany zasób API: ${method} ${pathname}`,
            code: "ENDPOINT_NOT_FOUND",
          });
          return;
        }

        // Static web frontend under the same portal URL
        if ((method === "GET" || method === "HEAD") && webDistDir) {
          if (serveStaticFile(res, webDistDir, pathname)) {
            return;
          }
        }

        sendJson(res, 404, {
          error: `Nie znaleziono zasobu: ${pathname}`,
          code: "NOT_FOUND",
        });
      } catch (error) {
        if (error instanceof TestLabError) {
          sendJson(res, error.statusCode, {
            error: error.message,
            code: error.code,
            issues: error.issues,
          });
          return;
        }

        const detail = error instanceof Error ? error.message : String(error);
        sendJson(res, 500, {
          error: "Wewnętrzny błąd portalu TestLab.",
          code: "INTERNAL_ERROR",
          detail,
        });
      }
    })();
  });
}

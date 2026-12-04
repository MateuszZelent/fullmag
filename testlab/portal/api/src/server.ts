import { existsSync, readFileSync, statSync } from "node:fs";
import http, { type IncomingMessage, type ServerResponse } from "node:http";
import path from "node:path";

import type {
  ActorRole,
  AuthoringClientId,
  ReconcileAttemptInput,
  ReferenceArtifactInput,
  ScenarioDraftInput,
  WorkerArtifactUploadRequest,
  WorkerClaimRequest,
  WorkerCompleteAttemptRequest,
  WorkerCredentialBinding,
  WorkerEventBatchRequest,
  WorkerHeartbeatRequest,
  WorkerRegisterInput,
} from "@testlab/contracts";
import {
  ForbiddenError,
  TestLabError,
  TestLabStore,
  ValidationError,
  type EnqueueRunInput,
} from "@testlab/orchestration";

export interface PortalServerOptions {
  readonly store: TestLabStore;
  readonly webDistDir?: string | null;
  readonly workerCredentials?: readonly WorkerCredentialBinding[];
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
    const parsed = JSON.parse(raw) as unknown;
    if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) {
      throw new ValidationError("Treść żądania musi być obiektem JSON.", [
        { field: "body", code: "INVALID_JSON_OBJECT", message: "Oczekiwano obiektu JSON." },
      ]);
    }
    return parsed as T;
  } catch (err) {
    if (err instanceof TestLabError) throw err;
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
  const { store, webDistDir = null } = options;
  const serverStartedAt = options.serverStartedAt ?? new Date().toISOString();

  // Map every configured bearer token to its portal-bound worker identity, type, and allowed environments.
  const credentialByToken = new Map<string, WorkerCredentialBinding>();
  for (const cred of options.workerCredentials ?? []) {
    const token = typeof cred.token === "string" ? cred.token.trim() : "";
    if (!token) continue;
    credentialByToken.set(token, cred);
  }

  const authenticateWorker = (req: IncomingMessage): WorkerCredentialBinding => {
    const auth = readHeaderString(req, "authorization");
    if (!auth || !auth.startsWith("Bearer ")) {
      throw new TestLabError(
        401,
        "WORKER_UNAUTHORIZED",
        "Wymagane poświadczenie wykonawcy (Authorization: Bearer <token>).",
      );
    }
    const token = auth.slice("Bearer ".length).trim();
    const binding = credentialByToken.get(token);
    if (!binding) {
      throw new TestLabError(
        401,
        "WORKER_UNAUTHORIZED",
        "Nieprawidłowe lub nieznane poświadczenie wykonawcy.",
      );
    }
    return binding;
  };

  const assertBoundWorkerIdentity = (
    binding: WorkerCredentialBinding,
    bodyWorkerId: unknown,
    bodyWorkerType?: unknown,
    bodyEnvironmentIds?: readonly string[],
  ): { environment_ids: readonly string[] | undefined } => {
    if (typeof bodyWorkerId !== "string" || bodyWorkerId.trim() !== binding.worker_id) {
      throw new ForbiddenError(
        `Poświadczenie należy do wykonawcy '${binding.worker_id}', nie '${String(bodyWorkerId ?? "")}'.`,
      );
    }
    if (bodyWorkerType !== undefined && bodyWorkerType !== binding.worker_type) {
      throw new ForbiddenError(
        `Poświadczenie '${binding.worker_id}' jest powiązane wyłącznie z typem '${binding.worker_type}'.`,
      );
    }
    const allowedEnvs = binding.allowed_environment_ids ?? [];
    if (allowedEnvs.length > 0) {
      if (Array.isArray(bodyEnvironmentIds) && bodyEnvironmentIds.length > 0) {
        const forbiddenEnv = bodyEnvironmentIds.find((envId) => !allowedEnvs.includes(envId));
        if (forbiddenEnv) {
          throw new ForbiddenError(
            `Wykonawca '${binding.worker_id}' nie ma uprawnień do środowiska '${forbiddenEnv}'.`,
          );
        }
        return { environment_ids: bodyEnvironmentIds };
      }
      return { environment_ids: allowedEnvs };
    }
    return { environment_ids: bodyEnvironmentIds };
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
            const card_url = `/?scenario=${encodeURIComponent(scenario.scenario_id)}&version=${encodeURIComponent(scenario.latest_version_id)}`;
            sendJson(res, 201, { scenario, card_url });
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
            const card_url = `/?scenario=${encodeURIComponent(scenario.scenario_id)}&version=${encodeURIComponent(version.version_id)}`;
            sendJson(res, reused ? 200 : 201, { scenario, version, reused, card_url });
            return;
          }

          const scenarioRollbackMatch = pathname.match(/^\/api\/scenarios\/([^/]+)\/rollback$/);
          if (method === "POST" && scenarioRollbackMatch) {
            const body = await readJsonBody<{
              target_version_id?: string | null;
              expected_previous_version_id?: string | null;
              actor?: string;
              actor_role?: ActorRole;
              reason?: string | null;
            }>(req);
            const headerRole = readHeaderString(req, "x-testlab-role") as ActorRole | null;
            const { scenario, activation } = store.rollbackScenarioVersion(
              scenarioRollbackMatch[1]!,
              {
                ...body,
                actor_role: body.actor_role ?? headerRole ?? "activator",
              },
            );
            sendJson(res, 200, { scenario, activation });
            return;
          }

          const scenarioActivationsMatch = pathname.match(/^\/api\/scenarios\/([^/]+)\/activations$/);
          if (method === "GET" && scenarioActivationsMatch) {
            sendJson(res, 200, {
              activations: store.listVersionActivations(scenarioActivationsMatch[1]!),
            });
            return;
          }

          // Authoring / demonstration sessions
          if (method === "GET" && pathname === "/api/authoring-sessions") {
            const sessions = store.listAuthoringSessions(url.searchParams.get("scenario_id"));
            sendJson(res, 200, { sessions });
            return;
          }

          if (method === "POST" && pathname === "/api/authoring-sessions") {
            const body = await readJsonBody<{
              scenario_id: string;
              environment_id?: string | null;
              client_id?: AuthoringClientId;
              author?: string;
              max_actions?: number;
              timeout_s?: number;
            }>(req);
            const session = store.startAuthoringSession(body);
            sendJson(res, 201, { session });
            return;
          }

          const sessionMatch = pathname.match(/^\/api\/authoring-sessions\/([^/]+)$/);
          if (method === "GET" && sessionMatch) {
            const session = store.getAuthoringSession(sessionMatch[1]!);
            if (!session) {
              sendJson(res, 404, { error: "Nie znaleziono sesji demonstracji.", code: "NOT_FOUND" });
              return;
            }
            sendJson(res, 200, { session });
            return;
          }

          const sessionActionsMatch = pathname.match(/^\/api\/authoring-sessions\/([^/]+)\/actions$/);
          if (method === "POST" && sessionActionsMatch) {
            const body = await readJsonBody<{
              action_type: string;
              selector_or_command?: string | null;
              observed_effect: string;
              payload?: Record<string, unknown>;
            }>(req);
            const session = store.recordAuthoringSessionAction(sessionActionsMatch[1]!, body);
            sendJson(res, 200, { session });
            return;
          }

          const sessionFinishMatch = pathname.match(/^\/api\/authoring-sessions\/([^/]+)\/finish$/);
          if (method === "POST" && sessionFinishMatch) {
            const session = store.finishAuthoringSession(sessionFinishMatch[1]!);
            sendJson(res, 200, { session, evidence_ids: session.evidence_ids });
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

          const versionDiffMatch = pathname.match(/^\/api\/versions\/([^/]+)\/diff$/);
          if (method === "GET" && versionDiffMatch) {
            const diff = store.diffScenarioVersions(
              versionDiffMatch[1]!,
              url.searchParams.get("against"),
            );
            sendJson(res, 200, { diff });
            return;
          }

          const versionVerifyMatch = pathname.match(/^\/api\/versions\/([^/]+)\/verify$/);
          if (method === "POST" && versionVerifyMatch) {
            const body = await readJsonBody<{
              environment_id?: string | null;
              requested_profile?: string | null;
              required_passes?: number;
              requested_by?: string;
            }>(req);
            const qualification = store.startVersionQualification(versionVerifyMatch[1]!, body);
            sendJson(res, 202, { qualification });
            return;
          }

          const versionQualsMatch = pathname.match(/^\/api\/versions\/([^/]+)\/qualifications$/);
          if (method === "GET" && versionQualsMatch) {
            sendJson(res, 200, {
              qualifications: store.listVersionQualifications(versionQualsMatch[1]!),
            });
            return;
          }

          const versionActivateMatch = pathname.match(/^\/api\/versions\/([^/]+)\/activate$/);
          if (method === "POST" && versionActivateMatch) {
            const body = await readJsonBody<{
              actor?: string;
              actor_role?: ActorRole;
              expected_previous_version_id?: string | null;
              criteria_review_approved?: boolean;
              reason?: string | null;
            }>(req);
            const headerRole = readHeaderString(req, "x-testlab-role") as ActorRole | null;
            const { scenario, activation } = store.activateScenarioVersion(
              versionActivateMatch[1]!,
              {
                ...body,
                actor_role: body.actor_role ?? headerRole ?? "activator",
              },
            );
            sendJson(res, 200, { scenario, activation });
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

          const attemptReconcileMatch = pathname.match(/^\/api\/attempts\/([^/]+)\/reconcile$/);
          if (method === "POST" && attemptReconcileMatch) {
            const body = await readJsonBody<ReconcileAttemptInput>(req);
            const headerRole = readHeaderString(req, "x-testlab-role") as ActorRole | null;
            const run = store.reconcileAttempt(attemptReconcileMatch[1]!, {
              ...body,
              actor_role: body.actor_role ?? headerRole ?? "operator",
            });
            sendJson(res, 200, { run });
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
            const binding = authenticateWorker(req);
            const body = await readJsonBody<WorkerRegisterInput>(req);
            const { environment_ids } = assertBoundWorkerIdentity(
              binding,
              body.worker_id,
              body.worker_type,
              body.environment_ids,
            );
            const worker = store.registerWorker({
              ...body,
              worker_id: binding.worker_id,
              worker_type: binding.worker_type,
              environment_ids,
            });
            sendJson(res, 200, { worker });
            return;
          }

          if (method === "POST" && pathname === "/api/workers/claim") {
            const binding = authenticateWorker(req);
            const body = await readJsonBody<WorkerClaimRequest>(req);
            const { environment_ids } = assertBoundWorkerIdentity(
              binding,
              body.worker_id,
              body.worker_type,
              body.environment_ids,
            );
            const assignment = store.claimNextAttempt({
              ...body,
              worker_id: binding.worker_id,
              worker_type: binding.worker_type,
              environment_ids,
            });
            if (!assignment) {
              sendNoContent(res);
              return;
            }
            sendJson(res, 200, { assignment });
            return;
          }

          const heartbeatMatch = pathname.match(/^\/api\/workers\/attempts\/([^/]+)\/heartbeat$/);
          if (method === "POST" && heartbeatMatch) {
            const binding = authenticateWorker(req);
            const body = await readJsonBody<WorkerHeartbeatRequest>(req);
            assertBoundWorkerIdentity(binding, body.worker_id);
            const attempt = store.heartbeatAttempt(heartbeatMatch[1]!, {
              ...body,
              worker_id: binding.worker_id,
            });
            sendJson(res, 200, {
              attempt,
              cancel_requested: attempt.cancel_requested,
              cancel_requested_at: attempt.cancel_requested_at,
            });
            return;
          }

          const workerEventsMatch = pathname.match(/^\/api\/workers\/attempts\/([^/]+)\/events$/);
          if (method === "POST" && workerEventsMatch) {
            const binding = authenticateWorker(req);
            const body = await readJsonBody<WorkerEventBatchRequest>(req);
            assertBoundWorkerIdentity(binding, body.worker_id);
            const events = store.appendAttemptEvents(workerEventsMatch[1]!, {
              ...body,
              worker_id: binding.worker_id,
            });
            sendJson(res, 200, { events });
            return;
          }

          const workerPackageMatch = pathname.match(/^\/api\/workers\/packages\/([a-f0-9]{64})$/);
          if (method === "GET" && workerPackageMatch) {
            authenticateWorker(req);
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
            const binding = authenticateWorker(req);
            const body = await readJsonBody<WorkerArtifactUploadRequest>(
              req,
              MAX_ARTIFACT_BODY_BYTES,
            );
            assertBoundWorkerIdentity(binding, body.worker_id);
            const artifact = store.uploadAttemptArtifact(workerArtifactsMatch[1]!, {
              ...body,
              worker_id: binding.worker_id,
            });
            sendJson(res, 201, { artifact });
            return;
          }

          const completeMatch = pathname.match(/^\/api\/workers\/attempts\/([^/]+)\/complete$/);
          if (method === "POST" && completeMatch) {
            const binding = authenticateWorker(req);
            const body = await readJsonBody<WorkerCompleteAttemptRequest>(req);
            assertBoundWorkerIdentity(binding, body.worker_id);
            const run = store.completeAttempt(completeMatch[1]!, {
              ...body,
              worker_id: binding.worker_id,
            });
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

        // Keep internal exception details in server logs; never leak stack/messages in HTTP 500 responses.
        console.error(
          JSON.stringify({
            event: "testlab.portal.internal_error",
            message: error instanceof Error ? error.message : String(error),
          }),
        );
        sendJson(res, 500, {
          error: "Wewnętrzny błąd portalu TestLab.",
          code: "INTERNAL_ERROR",
        });
      }
    })();
  });
}

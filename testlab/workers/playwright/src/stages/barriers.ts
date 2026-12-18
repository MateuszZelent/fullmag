import type { Frame, Page } from "@playwright/test";
import type { StageBarrierSpec } from "@testlab/contracts";

import { isFrameTarget } from "../guardian/GuardianSuite.js";

export interface StageSessionScopePin {
  readonly session_id: string;
  readonly session_epoch: string;
  readonly request_scope_epoch: string;
}

export interface StageScopeTrackerLike {
  getApiBaseUrl?(): string;
  current(): StageSessionScopePin | null;
  refreshFromStatus(): Promise<StageSessionScopePin | null>;
}

export interface StageBaselineSnapshot {
  readonly sceneRevision: number | null;
  readonly meshBuildRevision: number | null;
  readonly topologyRevision?: number | null;
  readonly latestMeshSuccessKey: string | null;
  readonly activeRunId: string | null;
  readonly activeRunStatus: string | null;
  readonly completedCommandIds: ReadonlySet<string>;
  readonly commandsRevision: number | null;
  readonly fieldRevision: number | string | null;
  readonly clientAckRevision?: number | null;
  readonly workspaceRevision: number | null;
  readonly visualizationStateRevision: number | null;
  readonly displayRevision: number | null;
  readonly sessionId: string | null;
  readonly sessionEpoch: string | null;
}

export interface StageMutationActivityTracker {
  inFlightCount(): number;
  getLastSubmittedCommandId(): string | null;
  getLastSubmittedRunId(): string | null;
  detach(): void;
}

export interface StageExecutionContext {
  readonly apiBaseUrl?: string;
  readonly authToken?: string | null;
  readonly packageDir?: string;
  readonly scopeTracker?: StageScopeTrackerLike;
  readonly runtimeCollector?: {
    recordInspectorRootRemount?(selector?: string): void;
  };
  readonly fetchImpl?: typeof fetch;
  readonly pollIntervalMs?: number;
  readonly defaultBarrierTimeoutMs?: number;
  readonly defaultAssertionTimeoutMs?: number;
  baseline?: StageBaselineSnapshot;
  lastSubmittedCommandId?: string | null;
  lastSubmittedRunId?: string | null;
  mutationTracker?: StageMutationActivityTracker;
  resolvedSessionScope?: StageSessionScopePin | null;
}

const SIMULATION_RUN_COMMAND_KINDS: ReadonlySet<string> = new Set([
  "solve",
  "run",
  "relax",
  "start",
  "resume",
  "compute_fields",
  "compute_energies",
]);

const TERMINAL_COMMAND_STATUSES: ReadonlySet<string> = new Set([
  "completed",
  "failed",
  "rejected",
  "cancelled",
]);

export const DEFAULT_MESH_BUILD_BARRIER_TIMEOUT_MS = 10 * 60 * 1000;
export const DEFAULT_SIMULATION_RUN_BARRIER_TIMEOUT_MS = 60 * 60 * 1000;
const LONG_COMPUTE_BARRIER_MAX_POLL_INTERVAL_MS = 2_000;

export function resolveComputeBarrierTimeoutMs(
  barrierTimeoutMs: number | undefined,
  defaultBarrierTimeoutMs: number | undefined,
  fallbackDefaultMs: number,
  env: Readonly<Record<string, string | undefined>> | undefined = (
    globalThis as { process?: { env?: Record<string, string | undefined> } }
  ).process?.env,
): number {
  if (typeof barrierTimeoutMs === "number" && Number.isFinite(barrierTimeoutMs) && barrierTimeoutMs > 0) {
    return barrierTimeoutMs;
  }
  if (
    typeof defaultBarrierTimeoutMs === "number" &&
    Number.isFinite(defaultBarrierTimeoutMs) &&
    defaultBarrierTimeoutMs > 0
  ) {
    return defaultBarrierTimeoutMs;
  }
  const rawScenarioMs = env?.TESTLAB_SCENARIO_TIMEOUT_MS;
  if (typeof rawScenarioMs === "string" && rawScenarioMs.trim().length > 0) {
    const parsed = Number(rawScenarioMs);
    if (Number.isFinite(parsed) && parsed >= 1) {
      return Math.trunc(parsed);
    }
  }
  return fallbackDefaultMs;
}

export interface SceneRevisionBarrierCheckInput {
  readonly baselineRevision: number | null | undefined;
  readonly observedRevision: number | null | undefined;
  readonly minDelta?: number;
}

export function checkSceneRevisionBarrier(input: SceneRevisionBarrierCheckInput): boolean {
  if (typeof input.observedRevision !== "number" || !Number.isFinite(input.observedRevision)) {
    return false;
  }
  const base =
    typeof input.baselineRevision === "number" && Number.isFinite(input.baselineRevision)
      ? input.baselineRevision
      : 0;
  const delta =
    typeof input.minDelta === "number" && Number.isFinite(input.minDelta) && input.minDelta >= 1
      ? input.minDelta
      : 1;
  return input.observedRevision >= base + delta;
}

export function resolveOwnerPage(root: Page | Frame): Page {
  const maybeFrame = root as unknown as { page?: () => Page };
  if (isFrameTarget(root) || typeof maybeFrame.page === "function") {
    return maybeFrame.page!();
  }
  return root as Page;
}

export function formatStageSessionScopeHeader(pin: StageSessionScopePin): string {
  return (
    `session=${encodeURIComponent(pin.session_id)}` +
    `&epoch=${encodeURIComponent(pin.session_epoch)}` +
    `&request_scope_epoch=${encodeURIComponent(pin.request_scope_epoch)}`
  );
}

export function resolveStageApiBaseUrl(
  root: Page | Frame,
  ctx?: StageExecutionContext,
): string | null {
  const candidates: Array<string | undefined> = [
    ctx?.apiBaseUrl,
    ctx?.scopeTracker?.getApiBaseUrl?.(),
    process.env.CONTROL_ROOM_API_BASE,
    process.env.CONTROL_ROOM_API_BASE_URL,
    process.env.TESTLAB_TARGET_OBSERVER_URL,
    process.env.TESTLAB_UI_TARGET_URL,
  ];

  for (const candidate of candidates) {
    if (typeof candidate === "string" && candidate.trim().length > 0) {
      return candidate.trim().replace(/\/+$/, "");
    }
  }

  try {
    const rawUrl = root.url();
    if (rawUrl && (rawUrl.startsWith("http://") || rawUrl.startsWith("https://"))) {
      return new URL(rawUrl).origin.replace(/\/+$/, "");
    }
  } catch {
    // Frame may still be at about:blank.
  }

  return null;
}

function buildApiHeaders(
  ctx: StageExecutionContext | undefined,
  pin: StageSessionScopePin | null,
): Record<string, string> {
  const headers: Record<string, string> = {
    Accept: "application/json",
  };
  const token = ctx?.authToken?.trim();
  if (token) {
    headers.Authorization = `Bearer ${token}`;
  }
  if (pin) {
    headers["x-fullmag-session-scope"] = formatStageSessionScopeHeader(pin);
  }
  return headers;
}

export interface FetchStageApiV2Options {
  readonly requireSessionScope?: boolean;
  readonly root?: Page | Frame;
}

async function resolveActiveStageSessionScope(
  root: Page | Frame | undefined,
  baseUrl: string,
  ctx: StageExecutionContext | undefined,
  forceRefresh = false,
): Promise<StageSessionScopePin | null> {
  if (!forceRefresh) {
    const trackerPin = ctx?.scopeTracker?.current() ?? null;
    if (trackerPin) {
      return trackerPin;
    }
    if (ctx?.resolvedSessionScope) {
      return ctx.resolvedSessionScope;
    }
  }

  if (ctx?.scopeTracker) {
    try {
      const refreshed = await ctx.scopeTracker.refreshFromStatus();
      if (ctx) {
        ctx.resolvedSessionScope = refreshed;
      }
      if (refreshed) {
        return refreshed;
      }
    } catch {
      // Fall through to hook / status probe.
    }
  }

  if (!forceRefresh && root) {
    try {
      const hookPin = await root.evaluate(() => {
        const hooks = (
          globalThis as unknown as {
            __FULLMAG_TEST_HOOKS__?: {
              getSessionScope?: () => {
                session_id?: string;
                session_epoch?: string | number;
                request_scope_epoch?: string;
              } | null;
            };
          }
        ).__FULLMAG_TEST_HOOKS__;
        const scope = hooks?.getSessionScope?.() ?? null;
        if (
          !scope ||
          typeof scope.session_id !== "string" ||
          scope.session_id.trim().length === 0
        ) {
          return null;
        }
        const epoch =
          scope.session_epoch !== undefined && scope.session_epoch !== null
            ? String(scope.session_epoch)
            : "1";
        const reqEpoch =
          typeof scope.request_scope_epoch === "string" &&
          scope.request_scope_epoch.trim().length > 0
            ? scope.request_scope_epoch.trim()
            : `local:${epoch}`;
        return {
          session_id: scope.session_id.trim(),
          session_epoch: epoch,
          request_scope_epoch: reqEpoch,
        };
      });
      if (hookPin) {
        if (ctx) {
          ctx.resolvedSessionScope = hookPin;
        }
        return hookPin;
      }
    } catch {
      // Fall through to status endpoint.
    }
  }

  const fetchFn = ctx?.fetchImpl ?? globalThis.fetch;
  try {
    const res = await fetchFn(`${baseUrl}/v2/sessions/current/status`, {
      method: "GET",
      headers: buildApiHeaders(ctx, null),
    });
    if (!res.ok) {
      if (ctx && res.status === 404) {
        ctx.resolvedSessionScope = null;
      }
      return null;
    }
    const text = await res.text();
    const body = text.trim() ? (JSON.parse(text) as Record<string, unknown>) : null;
    const rawSession =
      body && typeof body.session === "object" && body.session !== null
        ? (body.session as Record<string, unknown>)
        : null;
    if (
      !rawSession ||
      typeof rawSession.session_id !== "string" ||
      rawSession.session_id.trim().length === 0
    ) {
      return null;
    }
    const sessionEpoch =
      rawSession.session_epoch !== undefined && rawSession.session_epoch !== null
        ? String(rawSession.session_epoch)
        : "1";
    const requestScopeEpoch =
      typeof rawSession.request_scope_epoch === "string" &&
      rawSession.request_scope_epoch.trim().length > 0
        ? rawSession.request_scope_epoch.trim()
        : `local:${sessionEpoch}`;
    const pin: StageSessionScopePin = {
      session_id: rawSession.session_id.trim(),
      session_epoch: sessionEpoch,
      request_scope_epoch: requestScopeEpoch,
    };
    if (ctx) {
      ctx.resolvedSessionScope = pin;
    }
    return pin;
  } catch {
    return null;
  }
}

export async function fetchStageApiV2Json<T = Record<string, unknown>>(
  baseUrl: string,
  route: string,
  ctx?: StageExecutionContext,
  options?: FetchStageApiV2Options,
): Promise<{ readonly status: number; readonly data: T | null }> {
  const fetchFn = ctx?.fetchImpl ?? globalThis.fetch;
  let pin = ctx?.scopeTracker?.current() ?? ctx?.resolvedSessionScope ?? null;
  if (!pin && options?.requireSessionScope) {
    pin = await resolveActiveStageSessionScope(options.root, baseUrl, ctx, false);
  }
  let res = await fetchFn(`${baseUrl}${route}`, {
    method: "GET",
    headers: buildApiHeaders(ctx, pin),
  });
  if (
    res.status === 409 ||
    (options?.requireSessionScope && res.status === 400)
  ) {
    const refreshedPin = await resolveActiveStageSessionScope(
      options?.root,
      baseUrl,
      ctx,
      true,
    );
    if (refreshedPin) {
      res = await fetchFn(`${baseUrl}${route}`, {
        method: "GET",
        headers: buildApiHeaders(ctx, refreshedPin),
      });
    }
  }
  if (!res.ok) {
    return { status: res.status, data: null };
  }
  const text = await res.text();
  if (!text.trim()) {
    return { status: res.status, data: null };
  }
  return {
    status: res.status,
    data: JSON.parse(text) as T,
  };
}

export async function waitForAnimationFrames(
  root: Page | Frame,
  minFrames = 2,
): Promise<void> {
  const count = Math.max(1, Math.trunc(minFrames));
  await root.evaluate(async (framesToWait: number) => {
    const win = globalThis as unknown as {
      requestAnimationFrame?: (cb: (ts: number) => void) => number;
    };
    const raf =
      typeof win.requestAnimationFrame === "function"
        ? win.requestAnimationFrame.bind(win)
        : undefined;
    for (let i = 0; i < framesToWait; i += 1) {
      if (raf) {
        await new Promise<void>((resolve) => {
          raf(() => resolve());
        });
      } else {
        await Promise.resolve();
      }
    }
  }, count);
}

async function pollUntilDeadline(options: {
  readonly timeoutMs: number;
  readonly pollIntervalMs: number;
  readonly maxPollIntervalMs?: number;
  readonly timeoutMessage: () => string;
  readonly check: () => Promise<boolean>;
}): Promise<void> {
  const deadline = Date.now() + Math.max(25, options.timeoutMs);
  let interval = Math.max(5, options.pollIntervalMs);
  const maxInterval = Math.max(interval, options.maxPollIntervalMs ?? interval);

  while (true) {
    const satisfied = await options.check();
    if (satisfied) {
      return;
    }
    const remaining = deadline - Date.now();
    if (remaining <= 0) {
      throw new Error(options.timeoutMessage());
    }
    const waitSlice = Math.max(1, Math.min(interval, remaining));
    await new Promise<void>((resolve) => {
      setTimeout(resolve, waitSlice);
    });
    if (interval < maxInterval) {
      interval = Math.min(maxInterval, Math.round(interval * 1.35));
    }
  }
}

function isTrackedMutatingRequest(method: string, rawUrl: string): boolean {
  const upper = method.toUpperCase();
  if (upper !== "POST" && upper !== "PUT" && upper !== "PATCH" && upper !== "DELETE") {
    return false;
  }
  let pathname = rawUrl;
  try {
    if (rawUrl.startsWith("http://") || rawUrl.startsWith("https://")) {
      pathname = new URL(rawUrl).pathname;
    }
  } catch {
    // Keep raw path fallback.
  }
  if (pathname.includes("/client-acks") || pathname.endsWith("/visualization/ack")) {
    return false;
  }
  return true;
}

export function attachStageMutationTracker(page: Page): StageMutationActivityTracker {
  const activeRequests = new Set<unknown>();
  let lastSubmittedCommandId: string | null = null;
  let lastSubmittedRunId: string | null = null;

  const onRequest = (req: { method?: () => string; url?: () => string }): void => {
    const method = typeof req.method === "function" ? req.method() : "GET";
    const url = typeof req.url === "function" ? req.url() : "";
    if (isTrackedMutatingRequest(method, url)) {
      activeRequests.add(req);
    }
  };

  const onRequestDone = (req: unknown): void => {
    activeRequests.delete(req);
  };

  const onResponse = (res: {
    url?: () => string;
    status?: () => number;
    request?: () => { method?: () => string };
    json?: () => Promise<unknown>;
  }): void => {
    const method = res.request?.()?.method?.()?.toUpperCase() ?? "";
    const url = res.url?.() ?? "";
    const status = res.status?.() ?? 0;
    if (
      method === "POST" &&
      status >= 200 &&
      status < 300 &&
      url.includes("/v2/sessions/current/simulation/commands") &&
      typeof res.json === "function"
    ) {
      void res
        .json()
        .then((body) => {
          if (body && typeof body === "object") {
            const record = body as Record<string, unknown>;
            const cmdId =
              typeof record.command_id === "string"
                ? record.command_id
                : typeof (record.command as Record<string, unknown> | undefined)?.command_id ===
                    "string"
                  ? String((record.command as Record<string, unknown>).command_id)
                  : null;
            const runId =
              typeof record.run_id === "string"
                ? record.run_id
                : typeof (record.execution_binding as Record<string, unknown> | undefined)
                      ?.run_id === "string"
                  ? String((record.execution_binding as Record<string, unknown>).run_id)
                  : null;
            if (cmdId) {
              lastSubmittedCommandId = cmdId;
            }
            if (runId) {
              lastSubmittedRunId = runId;
            }
          }
        })
        .catch(() => {});
    }
  };

  const emitter = page as unknown as {
    on?: (ev: string, fn: (...args: any[]) => void) => void;
    off?: (ev: string, fn: (...args: any[]) => void) => void;
    removeListener?: (ev: string, fn: (...args: any[]) => void) => void;
  };

  emitter.on?.("request", onRequest);
  emitter.on?.("requestfinished", onRequestDone);
  emitter.on?.("requestfailed", onRequestDone);
  emitter.on?.("response", onResponse);

  return {
    inFlightCount: () => activeRequests.size,
    getLastSubmittedCommandId: () => lastSubmittedCommandId,
    getLastSubmittedRunId: () => lastSubmittedRunId,
    detach: () => {
      const remove = emitter.off?.bind(emitter) ?? emitter.removeListener?.bind(emitter);
      remove?.("request", onRequest);
      remove?.("requestfinished", onRequestDone);
      remove?.("requestfailed", onRequestDone);
      remove?.("response", onResponse);
      activeRequests.clear();
    },
  };
}

function asRecord(value: unknown): Record<string, unknown> | null {
  if (!value || typeof value !== "object" || Array.isArray(value)) {
    return null;
  }
  return value as Record<string, unknown>;
}

function extractNumericRevision(record: Record<string, unknown> | null, ...keys: string[]): number | null {
  if (!record) return null;
  for (const key of keys) {
    const val = record[key];
    if (typeof val === "number" && Number.isFinite(val)) {
      return val;
    }
  }
  return null;
}

export function computeMeshSuccessFingerprint(latestBody: Record<string, unknown> | null): string | null {
  if (!latestBody) return null;
  const lastSuccess = latestBody.last_success;
  const rev = extractNumericRevision(latestBody, "revision", "mesh_revision");
  const topBuildId = typeof latestBody.build_id === "string" ? latestBody.build_id : null;
  if (lastSuccess !== undefined && lastSuccess !== null) {
    return `${rev ?? 0}:${JSON.stringify(lastSuccess)}`;
  }
  if (topBuildId) {
    return `${rev ?? 0}:${topBuildId}`;
  }
  return null;
}

async function readUiHookSceneRevision(root: Page | Frame): Promise<{
  readonly hasHook: boolean;
  readonly revision: number | null;
}> {
  try {
    return await root.evaluate(() => {
      const hooks = (
        globalThis as unknown as {
          __FULLMAG_TEST_HOOKS__?: {
            getSceneRevision?: () => number | null;
          };
        }
      ).__FULLMAG_TEST_HOOKS__;
      if (!hooks || typeof hooks.getSceneRevision !== "function") {
        return { hasHook: false, revision: null };
      }
      const rev = hooks.getSceneRevision();
      return {
        hasHook: true,
        revision: typeof rev === "number" && Number.isFinite(rev) ? rev : null,
      };
    });
  } catch {
    return { hasHook: false, revision: null };
  }
}

export async function captureStageBaseline(
  root: Page | Frame,
  ctx?: StageExecutionContext,
): Promise<StageBaselineSnapshot> {
  const baseUrl = resolveStageApiBaseUrl(root, ctx);
  const hookScene = await readUiHookSceneRevision(root);

  let sceneRevision: number | null = hookScene.revision;
  let meshBuildRevision: number | null = null;
  let topologyRevision: number | null = null;
  let latestMeshSuccessKey: string | null = null;
  let activeRunId: string | null = null;
  let activeRunStatus: string | null = null;
  const completedCommandIds = new Set<string>();
  let commandsRevision: number | null = null;
  let fieldRevision: number | string | null = null;
  let clientAckRevision: number | null = null;
  let workspaceRevision: number | null = null;
  let visualizationStateRevision: number | null = null;
  let displayRevision: number | null = null;
  let sessionId: string | null = null;
  let sessionEpoch: string | null = null;

  if (baseUrl) {
    const [statusRes, sceneRes, meshLatestRes, currentRunRes, commandsRes, clientAcksRes] =
      await Promise.all([
        fetchStageApiV2Json<Record<string, unknown>>(
          baseUrl,
          "/v2/sessions/current/status",
          ctx,
        ).catch(() => ({ status: 0, data: null })),
        fetchStageApiV2Json<Record<string, unknown>>(
          baseUrl,
          "/v2/sessions/current/model/scene",
          ctx,
        ).catch(() => ({ status: 0, data: null })),
        fetchStageApiV2Json<Record<string, unknown>>(
          baseUrl,
          "/v2/sessions/current/meshing/builds/latest-successful",
          ctx,
        ).catch(() => ({ status: 0, data: null })),
        fetchStageApiV2Json<Record<string, unknown>>(
          baseUrl,
          "/v2/sessions/current/simulation/runs/current",
          ctx,
        ).catch(() => ({ status: 0, data: null })),
        fetchStageApiV2Json<Record<string, unknown>>(
          baseUrl,
          "/v2/sessions/current/simulation/commands",
          ctx,
        ).catch(() => ({ status: 0, data: null })),
        fetchStageApiV2Json<Record<string, unknown>>(
          baseUrl,
          "/v2/sessions/current/visualization/client-acks",
          ctx,
        ).catch(() => ({ status: 0, data: null })),
      ]);

    if (statusRes.data) {
      const sess = asRecord(statusRes.data.session);
      if (sess && typeof sess.session_id === "string") {
        sessionId = sess.session_id;
      }
      if (sess && sess.session_epoch !== undefined && sess.session_epoch !== null) {
        sessionEpoch = String(sess.session_epoch);
      }
      const resources = asRecord(statusRes.data.resources);
      const statusSceneRev = extractNumericRevision(resources, "scene_revision");
      if (statusSceneRev !== null) {
        sceneRevision = sceneRevision !== null ? Math.max(sceneRevision, statusSceneRev) : statusSceneRev;
      }
      fieldRevision =
        extractNumericRevision(resources, "field_revision", "fields_revision") ?? fieldRevision;
      meshBuildRevision = extractNumericRevision(resources, "mesh_build_revision", "mesh_revision");
      topologyRevision = extractNumericRevision(resources, "topology_revision");
      workspaceRevision = extractNumericRevision(resources, "workspace_revision");
      visualizationStateRevision = extractNumericRevision(
        resources,
        "visualization_state_revision",
      );
      displayRevision = extractNumericRevision(resources, "display_revision");
      commandsRevision = extractNumericRevision(resources, "commands_revision");
    }

    if (clientAcksRes.data) {
      clientAckRevision = extractNumericRevision(clientAcksRes.data, "revision");
    }

    if (sceneRes.data) {
      const apiSceneRev = extractNumericRevision(sceneRes.data, "revision", "scene_revision");
      if (apiSceneRev !== null) {
        sceneRevision = apiSceneRev;
      }
    }

    if (meshLatestRes.data) {
      const latestRev = extractNumericRevision(meshLatestRes.data, "revision", "mesh_revision");
      if (latestRev !== null) {
        meshBuildRevision = latestRev;
      }
      latestMeshSuccessKey = computeMeshSuccessFingerprint(meshLatestRes.data);
    }

    if (currentRunRes.data) {
      if (typeof currentRunRes.data.run_id === "string") {
        activeRunId = currentRunRes.data.run_id;
      }
      if (typeof currentRunRes.data.status === "string") {
        activeRunStatus = currentRunRes.data.status;
      }
    }

    if (commandsRes.data) {
      const qRev = extractNumericRevision(commandsRes.data, "revision");
      if (qRev !== null) {
        commandsRevision = qRev;
      }
      const cmds = Array.isArray(commandsRes.data.commands) ? commandsRes.data.commands : [];
      for (const item of cmds) {
        const rec = asRecord(item);
        if (
          rec &&
          typeof rec.command_id === "string" &&
          TERMINAL_COMMAND_STATUSES.has(String(rec.status ?? "").toLowerCase())
        ) {
          completedCommandIds.add(rec.command_id);
        }
      }
    }
  }

  return {
    sceneRevision,
    meshBuildRevision,
    topologyRevision,
    latestMeshSuccessKey,
    activeRunId,
    activeRunStatus,
    completedCommandIds,
    commandsRevision,
    fieldRevision,
    clientAckRevision,
    workspaceRevision,
    visualizationStateRevision,
    displayRevision,
    sessionId,
    sessionEpoch,
  };
}

function isMeshBuildStillActive(currentBuildBody: Record<string, unknown> | null): {
  readonly active: boolean;
  readonly errorMessage: string | null;
} {
  if (!currentBuildBody) {
    return { active: false, errorMessage: null };
  }
  if (
    typeof currentBuildBody.last_build_error === "string" &&
    currentBuildBody.last_build_error.trim().length > 0
  ) {
    return { active: false, errorMessage: currentBuildBody.last_build_error.trim() };
  }

  const activeBuild = currentBuildBody.active_build;
  if (activeBuild && typeof activeBuild === "object" && !Array.isArray(activeBuild)) {
    const rec = activeBuild as Record<string, unknown>;
    const rawStatus = String(rec.status ?? rec.phase ?? "running").toLowerCase();
    if (rawStatus === "failed" || rawStatus === "error" || rawStatus === "rejected") {
      const errDetail =
        typeof rec.error === "string" && rec.error.trim().length > 0
          ? rec.error.trim()
          : `active_build ended in state '${rawStatus}'`;
      return { active: false, errorMessage: errDetail };
    }
    if (rawStatus === "completed" || rawStatus === "idle" || rawStatus === "none") {
      return { active: false, errorMessage: null };
    }
    return { active: true, errorMessage: null };
  }

  const topStatus =
    typeof currentBuildBody.status === "string" ? currentBuildBody.status.toLowerCase() : "";
  if (topStatus === "failed" || topStatus === "error") {
    return { active: false, errorMessage: `mesh build status '${topStatus}'` };
  }
  if (topStatus === "running" || topStatus === "queued" || topStatus === "building") {
    return { active: true, errorMessage: null };
  }

  return { active: false, errorMessage: null };
}

export async function waitForApiV2Barrier(
  root: Page | Frame,
  barrier: StageBarrierSpec,
  ctx: StageExecutionContext = {},
): Promise<void> {
  // Attach mutation tracker synchronously before the first `await` when needed so
  // mutating requests emitted immediately after calling waitForApiV2Barrier are never missed.
  const ownsTracker =
    !ctx.mutationTracker &&
    (barrier.kind === "workspace_state_settled" ||
      barrier.kind === "mesh_build_completed" ||
      barrier.kind === "simulation_run_completed");
  const activeTracker =
    ctx.mutationTracker ??
    (ownsTracker ? attachStageMutationTracker(resolveOwnerPage(root)) : undefined);

  const pollIntervalMs = ctx.pollIntervalMs ?? 50;
  const baseUrl = resolveStageApiBaseUrl(root, ctx);

  try {
    switch (barrier.kind) {
      case "scene_revision_advance": {
        const timeoutMs = barrier.timeout_ms ?? ctx.defaultBarrierTimeoutMs ?? 15_000;
        const minDelta = barrier.min_delta ?? 1;
        const baselineRevision = ctx.baseline?.sceneRevision ?? 0;
        let lastObservedBackend: number | null = null;
        let lastObservedHook: number | null = null;

        await pollUntilDeadline({
          timeoutMs,
          pollIntervalMs,
          timeoutMessage: () =>
            `BARRIER_TIMEOUT(scene_revision_advance): expected scene_revision >= ${baselineRevision + minDelta} ` +
            `(baseline=${baselineRevision}, backend=${String(lastObservedBackend)}, uiHook=${String(lastObservedHook)})`,
          check: async () => {
            let backendOk = true;
            let sawAnySource = false;

            if (baseUrl) {
              const sceneRes = await fetchStageApiV2Json<Record<string, unknown>>(
                baseUrl,
                "/v2/sessions/current/model/scene",
                ctx,
              );
              let backendRev = extractNumericRevision(
                sceneRes.data,
                "revision",
                "scene_revision",
              );
              if (backendRev === null) {
                const statusRes = await fetchStageApiV2Json<Record<string, unknown>>(
                  baseUrl,
                  "/v2/sessions/current/status",
                  ctx,
                );
                backendRev = extractNumericRevision(
                  asRecord(statusRes.data?.resources),
                  "scene_revision",
                );
              }
              lastObservedBackend = backendRev;
              sawAnySource = true;
              backendOk = checkSceneRevisionBarrier({
                baselineRevision,
                observedRevision: backendRev,
                minDelta,
              });
            }

            const hookRes = await readUiHookSceneRevision(root);
            lastObservedHook = hookRes.revision;
            let hookOk = true;
            if (hookRes.hasHook && hookRes.revision !== null) {
              sawAnySource = true;
              hookOk = checkSceneRevisionBarrier({
                baselineRevision,
                observedRevision: hookRes.revision,
                minDelta,
              });
            }

            return sawAnySource && backendOk && hookOk;
          },
        });

        await waitForAnimationFrames(root, 1);
        return;
      }

      case "mesh_build_completed": {
        if (!baseUrl) {
          throw new Error(
            "BARRIER_CONFIG_ERROR(mesh_build_completed): apiBaseUrl could not be resolved.",
          );
        }
        const timeoutMs = resolveComputeBarrierTimeoutMs(
          barrier.timeout_ms,
          ctx.defaultBarrierTimeoutMs,
          DEFAULT_MESH_BUILD_BARRIER_TIMEOUT_MS,
        );
        const baselineMeshRev = ctx.baseline?.meshBuildRevision ?? 0;
        const baselineKey = ctx.baseline?.latestMeshSuccessKey ?? null;

        await pollUntilDeadline({
          timeoutMs,
          pollIntervalMs,
          maxPollIntervalMs:
            ctx.pollIntervalMs !== undefined
              ? pollIntervalMs
              : LONG_COMPUTE_BARRIER_MAX_POLL_INTERVAL_MS,
          timeoutMessage: () =>
            `BARRIER_TIMEOUT(mesh_build_completed): mesh build did not complete and publish a new revision within ${timeoutMs} ms.`,
          check: async () => {
            if (activeTracker && activeTracker.inFlightCount() > 0) {
              return false;
            }
            const [currentRes, latestRes, commandsRes] = await Promise.all([
              fetchStageApiV2Json<Record<string, unknown>>(
                baseUrl,
                "/v2/sessions/current/meshing/builds/current",
                ctx,
              ),
              fetchStageApiV2Json<Record<string, unknown>>(
                baseUrl,
                "/v2/sessions/current/meshing/builds/latest-successful",
                ctx,
              ),
              fetchStageApiV2Json<Record<string, unknown>>(
                baseUrl,
                "/v2/sessions/current/simulation/commands",
                ctx,
              ),
            ]);

            const currentCheck = isMeshBuildStillActive(currentRes.data);
            if (currentCheck.errorMessage) {
              throw new Error(`MESH_BUILD_FAILED: ${currentCheck.errorMessage}`);
            }
            if (
              latestRes.data &&
              typeof latestRes.data.last_build_error === "string" &&
              latestRes.data.last_build_error.trim().length > 0
            ) {
              throw new Error(`MESH_BUILD_FAILED: ${latestRes.data.last_build_error.trim()}`);
            }

            if (currentCheck.active) {
              return false;
            }

            if (commandsRes.data && Array.isArray(commandsRes.data.commands)) {
              const meshCmdInFlight = commandsRes.data.commands.some((item) => {
                const rec = asRecord(item);
                if (!rec) return false;
                const kind = String(rec.kind ?? "");
                const status = String(rec.status ?? "");
                return (
                  (kind === "mesh_build" || kind === "fdm_grid_refresh") &&
                  (status === "queued" ||
                    status === "accepted" ||
                    status === "dispatched" ||
                    status === "running")
                );
              });
              if (meshCmdInFlight) {
                return false;
              }
            }

            if (!latestRes.data) {
              return false;
            }
            const latestKey = computeMeshSuccessFingerprint(latestRes.data);
            if (!latestKey) {
              return false;
            }
            const latestRev =
              extractNumericRevision(latestRes.data, "revision", "mesh_revision") ?? 0;

            if (baselineKey !== null) {
              return latestRev > baselineMeshRev || latestKey !== baselineKey;
            }
            return true;
          },
        });
        return;
      }

      case "simulation_run_completed": {
        if (!baseUrl) {
          throw new Error(
            "BARRIER_CONFIG_ERROR(simulation_run_completed): apiBaseUrl could not be resolved.",
          );
        }
        const timeoutMs = resolveComputeBarrierTimeoutMs(
          barrier.timeout_ms,
          ctx.defaultBarrierTimeoutMs,
          DEFAULT_SIMULATION_RUN_BARRIER_TIMEOUT_MS,
        );
        const baselineCompletedCmds = ctx.baseline?.completedCommandIds ?? new Set<string>();
        const baselineRunId = ctx.baseline?.activeRunId ?? null;
        const baselineRunStatus = ctx.baseline?.activeRunStatus ?? null;
        let trackedCommandId: string | null =
          ctx.lastSubmittedCommandId ??
          ctx.mutationTracker?.getLastSubmittedCommandId() ??
          null;
        let trackedRunId: string | null =
          ctx.lastSubmittedRunId ?? ctx.mutationTracker?.getLastSubmittedRunId() ?? null;

        await pollUntilDeadline({
          timeoutMs,
          pollIntervalMs,
          maxPollIntervalMs:
            ctx.pollIntervalMs !== undefined
              ? pollIntervalMs
              : LONG_COMPUTE_BARRIER_MAX_POLL_INTERVAL_MS,
          timeoutMessage: () =>
            `BARRIER_TIMEOUT(simulation_run_completed): simulation command/run did not reach 'completed' within ${timeoutMs} ms ` +
            `(command=${String(trackedCommandId)}, run=${String(trackedRunId)}).`,
          check: async () => {
            if (!trackedCommandId) {
              trackedCommandId =
                ctx.lastSubmittedCommandId ??
                activeTracker?.getLastSubmittedCommandId() ??
                null;
            }
            if (!trackedRunId) {
              trackedRunId =
                ctx.lastSubmittedRunId ??
                activeTracker?.getLastSubmittedRunId() ??
                null;
            }
            if (!trackedCommandId && activeTracker && activeTracker.inFlightCount() > 0) {
              return false;
            }

            const queueRes = await fetchStageApiV2Json<Record<string, unknown>>(
              baseUrl,
              "/v2/sessions/current/simulation/commands",
              ctx,
            );

            if (queueRes.data) {
              const commands = Array.isArray(queueRes.data.commands)
                ? queueRes.data.commands
                : [];
              if (!trackedCommandId && commands.length > 0) {
                for (let i = commands.length - 1; i >= 0; i -= 1) {
                  const rec = asRecord(commands[i]);
                  if (!rec || typeof rec.command_id !== "string") continue;
                  if (baselineCompletedCmds.has(rec.command_id)) continue;
                  const cmdKind = typeof rec.kind === "string" ? rec.kind.trim() : "";
                  if (barrier.command_kind) {
                    if (cmdKind && cmdKind !== barrier.command_kind) {
                      continue;
                    }
                  } else if (
                    cmdKind &&
                    !SIMULATION_RUN_COMMAND_KINDS.has(cmdKind.toLowerCase())
                  ) {
                    continue;
                  }
                  trackedCommandId = rec.command_id;
                  if (typeof rec.run_id === "string" && rec.run_id.length > 0) {
                    trackedRunId = rec.run_id;
                  }
                  break;
                }
              }

              const activeQueueCount =
                (extractNumericRevision(queueRes.data, "pending_count") ?? 0) +
                (extractNumericRevision(queueRes.data, "accepted_count") ?? 0) +
                (extractNumericRevision(queueRes.data, "dispatched_count") ?? 0) +
                (extractNumericRevision(queueRes.data, "running_count") ?? 0);

              if (!trackedCommandId && activeQueueCount > 0) {
                return false;
              }
            }

            if (trackedCommandId) {
              const cmdDetailRes = await fetchStageApiV2Json<Record<string, unknown>>(
                baseUrl,
                `/v2/sessions/current/simulation/commands/${encodeURIComponent(trackedCommandId)}`,
                ctx,
              );
              if (!cmdDetailRes.data) {
                return false;
              }
              const cmdStatus = String(cmdDetailRes.data.status ?? "").toLowerCase();
              const completionStatus = String(
                cmdDetailRes.data.completion_status ?? "",
              ).toLowerCase();
              if (
                cmdStatus === "failed" ||
                cmdStatus === "rejected" ||
                completionStatus === "failed" ||
                completionStatus === "rejected"
              ) {
                const detailErr =
                  typeof cmdDetailRes.data.error === "string"
                    ? cmdDetailRes.data.error
                    : "command rejected or failed";
                throw new Error(
                  `SIMULATION_COMMAND_FAILED: command '${trackedCommandId}' ended with '${cmdStatus}' (${detailErr}).`,
                );
              }
              if (cmdStatus !== "completed") {
                return false;
              }
              if (
                typeof cmdDetailRes.data.run_id === "string" &&
                cmdDetailRes.data.run_id.trim().length > 0
              ) {
                trackedRunId = cmdDetailRes.data.run_id.trim();
              }
            }

            const runRoute = trackedRunId
              ? `/v2/sessions/current/simulation/runs/${encodeURIComponent(trackedRunId)}`
              : "/v2/sessions/current/simulation/runs/current";
            const runRes = await fetchStageApiV2Json<Record<string, unknown>>(
              baseUrl,
              runRoute,
              ctx,
            );
            if (!runRes.data) {
              return false;
            }
            const observedRunId =
              typeof runRes.data.run_id === "string" ? runRes.data.run_id : null;
            const runStatus = String(runRes.data.status ?? "").toLowerCase();
            if (
              runStatus === "failed" ||
              runStatus === "error" ||
              runStatus === "cancelled" ||
              runStatus === "rejected"
            ) {
              throw new Error(
                `SIMULATION_RUN_FAILED: run '${observedRunId ?? "current"}' ended with status '${runStatus}'.`,
              );
            }
            if (runStatus !== "completed") {
              return false;
            }
            if (
              !trackedCommandId &&
              baselineRunStatus === "completed" &&
              baselineRunId &&
              observedRunId === baselineRunId
            ) {
              return false;
            }

            const errorsRes = await fetchStageApiV2Json<Record<string, unknown>>(
              baseUrl,
              "/v2/sessions/current/diagnostics/session-errors",
              ctx,
              { requireSessionScope: true, root },
            );
            if (errorsRes.status !== 200 || !errorsRes.data) {
              throw new Error(
                `SESSION_ERRORS_CHECK_FAILED: GET /v2/sessions/current/diagnostics/session-errors failed with HTTP ${errorsRes.status} (required 200 OK with X-Fullmag-Session-Scope).`,
              );
            }
            const rawEntries = Array.isArray(errorsRes.data.entries)
              ? errorsRes.data.entries
              : Array.isArray(errorsRes.data.errors)
                ? errorsRes.data.errors
                : null;
            if (!rawEntries) {
              throw new Error(
                "SESSION_ERRORS_CHECK_FAILED: /v2/sessions/current/diagnostics/session-errors payload missing 'entries' array.",
              );
            }
            const fatalEntries = rawEntries.filter((entry) => {
              const rec = asRecord(entry);
              if (!rec) return false;
              const sev = String(rec.severity ?? "error").toLowerCase();
              return sev === "error";
            });
            if (fatalEntries.length > 0) {
              const first = asRecord(fatalEntries[0]);
              const summary = String(
                first?.message ?? first?.title ?? first?.code ?? "session diagnostic error",
              );
              throw new Error(
                `SESSION_ERRORS_PRESENT: /v2/sessions/current/diagnostics/session-errors reported ${fatalEntries.length} error(s): ${summary}`,
              );
            }

            return true;
          },
        });
        return;
      }

      case "field_revision_rendered": {
        const timeoutMs = barrier.timeout_ms ?? ctx.defaultBarrierTimeoutMs ?? 30_000;
        const minFrames = barrier.min_frames ?? 2;
        const baselineFieldRev = ctx.baseline?.fieldRevision ?? null;
        const baselineTopologyRev = ctx.baseline?.topologyRevision ?? null;
        const baselineClientAckRev = ctx.baseline?.clientAckRevision ?? null;
        const baselineMeshRev = ctx.baseline?.meshBuildRevision ?? 0;

        await pollUntilDeadline({
          timeoutMs,
          pollIntervalMs,
          timeoutMessage: () =>
            `BARRIER_TIMEOUT(field_revision_rendered): field/viewport revision did not render within ${timeoutMs} ms.`,
          check: async () => {
            let revisionReady = true;

            if (baseUrl) {
              const [statusRes, clientAcksRes] = await Promise.all([
                fetchStageApiV2Json<Record<string, unknown>>(
                  baseUrl,
                  "/v2/sessions/current/status",
                  ctx,
                ),
                fetchStageApiV2Json<Record<string, unknown>>(
                  baseUrl,
                  "/v2/sessions/current/visualization/client-acks",
                  ctx,
                ).catch(() => ({ status: 0, data: null })),
              ]);

              if (!statusRes.data) {
                revisionReady = false;
              } else {
                const resources = asRecord(statusRes.data.resources);
                const fieldRev = extractNumericRevision(
                  resources,
                  "field_revision",
                  "fields_revision",
                );
                const topologyRev = extractNumericRevision(resources, "topology_revision");
                const meshRev =
                  extractNumericRevision(resources, "mesh_revision", "topology_revision") ?? 0;
                const ackRev = extractNumericRevision(clientAcksRes.data, "revision");

                const topologyAdvanced =
                  baselineTopologyRev !== null &&
                  topologyRev !== null &&
                  topologyRev > baselineTopologyRev;
                const clientAckAdvanced =
                  baselineClientAckRev !== null &&
                  ackRev !== null &&
                  ackRev > baselineClientAckRev;

                if (typeof baselineFieldRev === "number" && baselineFieldRev > 0) {
                  revisionReady =
                    (fieldRev !== null && fieldRev > baselineFieldRev) ||
                    topologyAdvanced ||
                    clientAckAdvanced;
                } else if (baselineFieldRev === 0) {
                  revisionReady =
                    (fieldRev !== null && fieldRev > 0) ||
                    meshRev > baselineMeshRev ||
                    topologyAdvanced ||
                    clientAckAdvanced;
                } else {
                  revisionReady =
                    (fieldRev !== null && fieldRev >= 0) ||
                    meshRev > 0 ||
                    clientAckAdvanced;
                }
              }
            }

            if (!revisionReady) {
              return false;
            }

            const domCheck = await root.evaluate(() => {
              const win = globalThis as unknown as {
                document?: { querySelector?: (sel: string) => any };
                __FULLMAG_TEST_HOOKS__?: {
                  getWebGLHealth?: () => {
                    hasContext: boolean;
                    isContextLost: boolean;
                    drawingBuffer: [number, number];
                  } | null;
                };
              };
              const vp = win.document?.querySelector?.('[data-testid="viewport-3d"]');
              if (vp && vp.getAttribute?.("data-topology-freshness") === "loading") {
                return false;
              }
              const health = win.__FULLMAG_TEST_HOOKS__?.getWebGLHealth?.() ?? null;
              if (health) {
                if (!health.hasContext || health.isContextLost) {
                  return false;
                }
                if (health.drawingBuffer[0] <= 0 || health.drawingBuffer[1] <= 0) {
                  return false;
                }
              }
              return true;
            });

            return domCheck;
          },
        });

        await waitForAnimationFrames(root, minFrames);
        return;
      }

      case "workspace_state_settled": {
        const timeoutMs = barrier.timeout_ms ?? ctx.defaultBarrierTimeoutMs ?? 15_000;
        const resourceRoute =
          barrier.resource === "selection"
            ? "/v2/sessions/current/workspace/selection"
            : barrier.resource === "layout"
              ? "/v2/sessions/current/workspace/layout"
              : barrier.resource === "ribbon"
                ? "/v2/sessions/current/workspace/ribbon"
                : barrier.resource === "visualization"
                  ? "/v2/sessions/current/visualization/state"
                  : "/v2/sessions/current/status";

        await pollUntilDeadline({
          timeoutMs,
          pollIntervalMs,
          timeoutMessage: () =>
            `BARRIER_TIMEOUT(workspace_state_settled): workspace resource '${barrier.resource ?? "status"}' did not settle within ${timeoutMs} ms.`,
          check: async () => {
            if (activeTracker && activeTracker.inFlightCount() > 0) {
              return false;
            }

            if (baseUrl) {
              const res = await fetchStageApiV2Json<Record<string, unknown>>(
                baseUrl,
                resourceRoute,
                ctx,
              );
              if (res.status === 404 && !barrier.resource) {
                const isNoSession = await root.evaluate(() => {
                  const doc = (globalThis as any).document;
                  return Boolean(doc?.querySelector?.('[data-state="no-session"]'));
                });
                if (!isNoSession) {
                  return false;
                }
              } else if (res.status < 200 || res.status >= 300) {
                return false;
              } else if (
                barrier.resource === "selection" &&
                res.data &&
                typeof res.data.selected_node_id === "string" &&
                res.data.selected_node_id.length > 0
              ) {
                const selectedNodeId = res.data.selected_node_id;
                const domSelectionSynced = await root.evaluate((nodeId: string) => {
                  const doc = (globalThis as any).document;
                  const escaped = nodeId.replace(/\\/g, "\\\\").replace(/"/g, '\\"');
                  const row = doc?.querySelector?.(`[data-node-id="${escaped}"]`);
                  if (!row) {
                    // Tree dock may be collapsed; do not block if node row is unmounted.
                    return true;
                  }
                  return (
                    row.getAttribute?.("aria-selected") === "true" ||
                    row.getAttribute?.("data-active") === "true"
                  );
                }, selectedNodeId);
                if (!domSelectionSynced) {
                  return false;
                }
              }
            }

            await waitForAnimationFrames(root, 2);
            return !activeTracker || activeTracker.inFlightCount() === 0;
          },
        });
        return;
      }

      case "project_lifecycle_state": {
        const timeoutMs = barrier.timeout_ms ?? ctx.defaultBarrierTimeoutMs ?? 30_000;
        const expectedState = barrier.expected_state?.trim();
        const normalizedExpectedLower = expectedState?.toLowerCase() ?? "";
        const expectsEmptyProjectState =
          normalizedExpectedLower === "no project" ||
          normalizedExpectedLower === "no-session" ||
          normalizedExpectedLower === "empty";
        const expectNoSession =
          barrier.expect_no_session === true || expectsEmptyProjectState;
        const baselineSessionId = ctx.baseline?.sessionId ?? null;
        const baselineSessionEpoch = ctx.baseline?.sessionEpoch ?? null;

        await pollUntilDeadline({
          timeoutMs,
          pollIntervalMs,
          timeoutMessage: () =>
            `BARRIER_TIMEOUT(project_lifecycle_state): expected_state=${String(expectedState ?? "*")} ` +
            `expect_no_session=${String(expectNoSession)} did not converge within ${timeoutMs} ms.`,
          check: async () => {
            let statusHttpCode: number | null = null;
            let observedSessionId: string | null = null;
            let observedSessionEpoch: string | null = null;

            if (ctx.scopeTracker) {
              try {
                const refreshed = await ctx.scopeTracker.refreshFromStatus();
                ctx.resolvedSessionScope = refreshed;
                statusHttpCode = refreshed ? 200 : 404;
                observedSessionId = refreshed?.session_id ?? null;
                observedSessionEpoch = refreshed?.session_epoch ?? null;
              } catch {
                return false;
              }
            } else if (baseUrl) {
              const statusRes = await fetchStageApiV2Json<Record<string, unknown>>(
                baseUrl,
                "/v2/sessions/current/status",
                ctx,
              );
              statusHttpCode = statusRes.status;
              if (statusHttpCode === 404) {
                ctx.resolvedSessionScope = null;
              }
              const sess = asRecord(statusRes.data?.session);
              if (sess && typeof sess.session_id === "string") {
                observedSessionId = sess.session_id;
              }
              if (sess && sess.session_epoch !== undefined && sess.session_epoch !== null) {
                observedSessionEpoch = String(sess.session_epoch);
              }
            }

            if (expectNoSession) {
              if (statusHttpCode !== null && statusHttpCode !== 404) {
                return false;
              }
            } else if (statusHttpCode !== null && statusHttpCode !== 200) {
              return false;
            } else if (
              !expectedState &&
              baselineSessionId !== null &&
              observedSessionId !== null &&
              observedSessionId === baselineSessionId &&
              observedSessionEpoch === baselineSessionEpoch
            ) {
              return false;
            }

            const domMatched = await root.evaluate(
              (args: {
                expectNoSession: boolean;
                expectsEmptyProjectState: boolean;
                expectedState?: string;
                statusHttpCode: number | null;
              }) => {
                const doc = (globalThis as any).document;
                if (!doc || typeof doc.querySelector !== "function") {
                  return !args.expectedState;
                }
                const statusEl = doc.querySelector("[data-project-document-state]");
                const attrVal =
                  statusEl?.getAttribute?.("data-project-document-state")?.trim() ?? "";
                const fullTextVal = (statusEl?.textContent ?? "").trim();
                const nameSpanVal = (
                  statusEl?.querySelector?.(".fm-header__project-status-name")?.textContent ?? ""
                ).trim();
                const strippedTextVal = fullTextVal
                  .replace(/\s*·\s*(?:unsaved|saving\u2026?|saving\.{0,3})$/i, "")
                  .trim();
                const hasNoSessionMarker = Boolean(
                  doc.querySelector(
                    '[data-state="no-session"], [data-project-workspace-session-state="no-session"]',
                  ),
                );

                if (args.expectNoSession || args.expectsEmptyProjectState) {
                  // In real Control Room, ProjectDocumentStatus returns null when state === "empty".
                  if (!statusEl) {
                    return hasNoSessionMarker || args.statusHttpCode === 404;
                  }
                  return (
                    attrVal === "empty" ||
                    attrVal === "no-session" ||
                    attrVal === "No project" ||
                    fullTextVal === "No project" ||
                    (args.expectedState !== undefined &&
                      (attrVal === args.expectedState || fullTextVal === args.expectedState))
                  );
                }

                if (args.expectedState) {
                  if (!statusEl) {
                    return false;
                  }
                  return (
                    attrVal === args.expectedState ||
                    fullTextVal === args.expectedState ||
                    nameSpanVal === args.expectedState ||
                    strippedTextVal === args.expectedState
                  );
                }

                if (statusEl) {
                  return attrVal !== "loading" && attrVal !== "error";
                }
                return true;
              },
              {
                expectNoSession,
                expectsEmptyProjectState,
                expectedState,
                statusHttpCode,
              },
            );

            return domMatched;
          },
        });
        return;
      }
    }
  } finally {
    if (ownsTracker && activeTracker) {
      activeTracker.detach();
    }
  }
}

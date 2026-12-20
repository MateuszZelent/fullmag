import { createHash } from "node:crypto";
import { existsSync, readFileSync, realpathSync } from "node:fs";
import path from "node:path";

import type { SolverExecutionSpec, UiSeedSpec } from "@testlab/contracts";

export interface SessionScopePin {
  readonly session_id: string;
  readonly session_epoch: string;
  readonly request_scope_epoch: string;
}

export function formatSessionScopeHeader(pin: SessionScopePin): string {
  return (
    `session=${encodeURIComponent(pin.session_id)}` +
    `&epoch=${encodeURIComponent(pin.session_epoch)}` +
    `&request_scope_epoch=${encodeURIComponent(pin.request_scope_epoch)}`
  );
}

function normalizeBaseUrl(apiBaseUrl: string): string {
  return apiBaseUrl.replace(/\/+$/, "");
}

function buildAuthHeaders(authToken?: string | null): Record<string, string> {
  const headers: Record<string, string> = {
    Accept: "application/json",
  };
  if (authToken && authToken.trim().length > 0) {
    headers.Authorization = `Bearer ${authToken.trim()}`;
  }
  return headers;
}

function isDisposableFmvIdentifier(value: unknown): boolean {
  if (typeof value !== "string") return false;
  const trimmed = value.trim();
  return trimmed.startsWith("fmv-") || trimmed.startsWith("fmv_");
}

function isDisposableFmvSession(record: Record<string, unknown>): boolean {
  return (
    isDisposableFmvIdentifier(record.name) ||
    isDisposableFmvIdentifier(record.session_id)
  );
}

export function resolveSafePackageFile(packageDir: string, relFilePath: string): string {
  const normalized = path.posix.normalize(relFilePath.replace(/\\/g, "/"));
  if (
    !normalized ||
    normalized === "." ||
    normalized.startsWith("..") ||
    normalized.startsWith("/") ||
    path.isAbsolute(relFilePath)
  ) {
    throw new Error(`Invalid seed fixture path '${relFilePath}': path traversal is forbidden.`);
  }
  const rootResolved = path.resolve(packageDir);
  const candidate = path.resolve(rootResolved, normalized);
  if (!candidate.startsWith(`${rootResolved}${path.sep}`)) {
    throw new Error(`Seed fixture path '${relFilePath}' escapes packageDir.`);
  }
  if (existsSync(rootResolved) && existsSync(candidate)) {
    const realRoot = realpathSync(rootResolved);
    const realCandidate = realpathSync(candidate);
    if (!realCandidate.startsWith(`${realRoot}${path.sep}`)) {
      throw new Error(`Seed fixture symlink '${relFilePath}' escapes packageDir.`);
    }
  }
  return candidate;
}

export interface ActiveWorktreeGuardOptions {
  readonly apiBaseUrl: string;
  readonly isActiveUserWorktree: boolean;
  readonly allowDisposableReplace?: boolean;
  readonly authToken?: string | null;
}

export async function assertActiveWorktreeSessionSafe(
  options: ActiveWorktreeGuardOptions,
): Promise<void> {
  if (!options.isActiveUserWorktree || options.allowDisposableReplace === true) {
    return;
  }
  const base = normalizeBaseUrl(options.apiBaseUrl);
  const res = await fetch(`${base}/v2/sessions/current`, {
    method: "GET",
    headers: buildAuthHeaders(options.authToken),
  });
  if (res.status === 404) {
    return;
  }
  if (!res.ok) {
    throw new Error(
      `ACTIVE_USER_SESSION_PROTECTED: unable to verify active session on worktree (HTTP ${res.status}).`,
    );
  }
  const text = await res.text();
  const body = text ? (JSON.parse(text) as unknown) : null;
  if (!body || typeof body !== "object" || Array.isArray(body)) {
    return;
  }
  const record = body as Record<string, unknown>;
  if (!isDisposableFmvSession(record)) {
    const label = String(record.name ?? record.session_id ?? "unknown");
    throw new Error(
      `ACTIVE_USER_SESSION_PROTECTED: refusing to replace active user session '${label}' on developer worktree without allowDisposableReplace=true.`,
    );
  }
}

export class SessionScopeTracker {
  private readonly apiBaseUrl: string;
  private readonly authToken?: string;
  private currentPin: SessionScopePin | null = null;
  private readonly observedLineage: SessionScopePin[] = [];

  constructor(
    apiBaseUrl: string,
    initialPin: SessionScopePin | null = null,
    options?: { readonly authToken?: string },
  ) {
    this.apiBaseUrl = normalizeBaseUrl(apiBaseUrl);
    this.authToken = options?.authToken;
    if (initialPin) {
      this.currentPin = initialPin;
      this.observedLineage.push(initialPin);
    }
  }

  getApiBaseUrl(): string {
    return this.apiBaseUrl;
  }

  current(): SessionScopePin | null {
    return this.currentPin;
  }

  lineage(): SessionScopePin[] {
    return [...this.observedLineage];
  }

  async refreshFromStatus(): Promise<SessionScopePin | null> {
    const res = await fetch(`${this.apiBaseUrl}/v2/sessions/current/status`, {
      method: "GET",
      headers: buildAuthHeaders(this.authToken),
    });
    if (res.status === 404) {
      this.currentPin = null;
      return null;
    }
    if (!res.ok) {
      throw new Error(
        `Failed to refresh session scope from /v2/sessions/current/status (HTTP ${res.status}).`,
      );
    }
    const text = await res.text();
    const body = text ? (JSON.parse(text) as Record<string, unknown>) : null;
    const rawSession =
      body && typeof body.session === "object" && body.session !== null
        ? (body.session as Record<string, unknown>)
        : null;
    if (!rawSession || typeof rawSession.session_id !== "string" || !rawSession.session_id.trim()) {
      this.currentPin = null;
      return null;
    }
    const sessionId = rawSession.session_id.trim();
    const sessionEpoch =
      rawSession.session_epoch !== undefined && rawSession.session_epoch !== null
        ? String(rawSession.session_epoch)
        : "1";
    const requestScopeEpoch =
      typeof rawSession.request_scope_epoch === "string" &&
      rawSession.request_scope_epoch.trim().length > 0
        ? rawSession.request_scope_epoch.trim()
        : `local:${sessionEpoch}`;

    const pin: SessionScopePin = {
      session_id: sessionId,
      session_epoch: sessionEpoch,
      request_scope_epoch: requestScopeEpoch,
    };

    const alreadyRecorded = this.observedLineage.some(
      (entry) =>
        entry.session_id === pin.session_id && entry.session_epoch === pin.session_epoch,
    );
    if (!alreadyRecorded) {
      this.observedLineage.push(pin);
    }
    this.currentPin = pin;
    return pin;
  }
}

export interface SeedControlRoomSessionOptions {
  readonly apiBaseUrl: string;
  readonly attemptId: string;
  readonly seed: UiSeedSpec;
  readonly packageDir: string;
  readonly isActiveUserWorktree: boolean;
  readonly allowDisposableReplace?: boolean;
  readonly laneSpec?: SolverExecutionSpec | null;
  readonly allocatedGpuUuid?: string | null;
  readonly authoringPin?: string | null;
  readonly authToken?: string | null;
}

function inferBackendFromPythonSeed(source: string): "fem" | "fdm" {
  // Strip triple-quoted strings/docstrings and single-line `#` comments before scanning so
  // commented-out or documented examples never override the active `study.engine(...)` call.
  const withoutTripleQuoted = source.replace(/"""[\s\S]*?"""|'''[\s\S]*?'''/g, " ");
  const withoutComments = withoutTripleQuoted
    .split(/\r?\n/)
    .map((line) => line.replace(/#.*$/, ""))
    .join("\n");
  const engineRe = /(?:^|[^\w.])\w+\.engine\(\s*(?:backend\s*=\s*)?["'](fem|fdm|fdm_multilayer)["']/gi;
  let lastMatch: string | null = null;
  for (const m of withoutComments.matchAll(engineRe)) {
    if (m[1]) lastMatch = m[1].toLowerCase();
  }
  return lastMatch === "fem" ? "fem" : "fdm";
}

function resolveSessionCreatePayload(
  attemptId: string,
  laneSpec?: SolverExecutionSpec | null,
  allocatedGpuUuid?: string | null,
  inferredBackend?: "fem" | "fdm",
): Record<string, unknown> {
  const backend = laneSpec?.discretization
    ? laneSpec.discretization === "fem"
      ? "fem"
      : "fdm"
    : (inferredBackend ?? "fdm");
  const device = laneSpec?.device === "gpu" ? "gpu" : "cpu";
  const precision = laneSpec?.precision === "single" ? "single" : "double";
  const payload: Record<string, unknown> = {
    name: `fmv-${attemptId}`,
    backend,
    device,
    precision,
    replace_current: true,
  };
  if (device === "gpu" && allocatedGpuUuid && allocatedGpuUuid.trim().length > 0) {
    payload.gpu_selection = {
      selector: "required",
      device_uuids: [allocatedGpuUuid.trim()],
    };
  }
  return payload;
}

async function waitForModelReadinessIfAvailable(
  base: string,
  pin: SessionScopePin,
  authToken?: string | null,
  timeoutMs = 15_000,
): Promise<void> {
  const deadline = Date.now() + timeoutMs;
  const headers = {
    ...buildAuthHeaders(authToken),
    "x-fullmag-session-scope": formatSessionScopeHeader(pin),
  };
  while (Date.now() < deadline) {
    const res = await fetch(`${base}/v2/sessions/current/model/readiness`, {
      method: "GET",
      headers,
    });
    if (res.status === 404) {
      return;
    }
    if (!res.ok) {
      throw new Error(
        `Model readiness probe failed after script/archive seed (HTTP ${res.status}).`,
      );
    }
    const text = await res.text();
    const body = text ? (JSON.parse(text) as { status?: string }) : null;
    if (!body || body.status !== "loading") {
      return;
    }
    await new Promise((r) => setTimeout(r, 100));
  }
  throw new Error("Timed out waiting for /v2/sessions/current/model/readiness to leave 'loading'.");
}

async function applyWorkspaceStateIfPresent(options: {
  readonly base: string;
  readonly packageDir: string;
  readonly workspaceStatePath?: string;
  readonly pin: SessionScopePin | null;
  readonly authToken?: string | null;
}): Promise<void> {
  if (!options.workspaceStatePath) {
    return;
  }
  const fullPath = resolveSafePackageFile(options.packageDir, options.workspaceStatePath);
  if (!existsSync(fullPath)) {
    throw new Error(`Workspace state fixture '${options.workspaceStatePath}' does not exist.`);
  }
  const raw = readFileSync(fullPath, "utf8");
  const parsed = JSON.parse(raw) as Record<string, unknown>;
  if (!options.pin || !parsed || typeof parsed !== "object") {
    return;
  }

  const headers: Record<string, string> = {
    ...buildAuthHeaders(options.authToken),
    "Content-Type": "application/json",
    "x-fullmag-session-scope": formatSessionScopeHeader(options.pin),
  };

  const targets: Array<{ method: "PUT" | "PATCH"; url: string; payload: unknown }> = [];
  if (parsed.layout !== undefined) {
    targets.push({
      method: "PUT",
      url: `${options.base}/v2/sessions/current/workspace/layout`,
      payload: parsed.layout,
    });
  }
  if (parsed.ribbon !== undefined) {
    targets.push({
      method: "PUT",
      url: `${options.base}/v2/sessions/current/workspace/ribbon`,
      payload: parsed.ribbon,
    });
  }
  if (parsed.selection !== undefined) {
    targets.push({
      method: "PUT",
      url: `${options.base}/v2/sessions/current/workspace/selection`,
      payload: parsed.selection,
    });
  }
  const vizPayload = parsed.visualization ?? parsed.visualization_state;
  if (vizPayload !== undefined) {
    targets.push({
      method: "PATCH",
      url: `${options.base}/v2/sessions/current/visualization/state`,
      payload: vizPayload,
    });
  }

  for (const item of targets) {
    const res = await fetch(item.url, {
      method: item.method,
      headers,
      body: JSON.stringify(item.payload),
    });
    if (!res.ok && res.status !== 404) {
      const detail = await res.text().catch(() => "");
      throw new Error(
        `Failed to apply workspace state (${item.method} ${item.url} -> HTTP ${res.status}): ${detail.slice(0, 200)}`,
      );
    }
  }
}

export function decodeFmsFixtureToBase64(rawBytes: Buffer): string {
  const prefix = rawBytes.subarray(0, 7).toString("utf8");
  if (prefix === "base64:") {
    const encodedPayload = rawBytes.subarray(7).toString("utf8").trim();
    const decoded = Buffer.from(encodedPayload, "base64");
    return decoded.toString("base64");
  }
  return rawBytes.toString("base64");
}

export async function seedControlRoomSession(
  options: SeedControlRoomSessionOptions,
): Promise<SessionScopeTracker> {
  const base = normalizeBaseUrl(options.apiBaseUrl);

  // Validate package fixture paths fail-closed BEFORE any HTTP check or mutation.
  if (options.seed.kind === "python_script") {
    resolveSafePackageFile(options.packageDir, options.seed.script_path);
  } else if (options.seed.kind === "fms_archive") {
    resolveSafePackageFile(options.packageDir, options.seed.archive_path);
  }
  if (options.seed.workspace_state_path) {
    resolveSafePackageFile(options.packageDir, options.seed.workspace_state_path);
  }

  await assertActiveWorktreeSessionSafe({
    apiBaseUrl: base,
    isActiveUserWorktree: options.isActiveUserWorktree,
    allowDisposableReplace: options.allowDisposableReplace,
    authToken: options.authToken,
  });

  const tracker = new SessionScopeTracker(base, null, {
    authToken: options.authToken ?? undefined,
  });
  const baseHeaders = buildAuthHeaders(options.authToken);

  if (options.seed.kind === "empty_workspace") {
    const listRes = await fetch(`${base}/v2/sessions`, {
      method: "GET",
      headers: baseHeaders,
    });
    if (!listRes.ok) {
      throw new Error(`Failed to list /v2/sessions for empty_workspace seed (HTTP ${listRes.status}).`);
    }
    const listText = await listRes.text();
    const listBody = listText
      ? (JSON.parse(listText) as {
          sessions?: ReadonlyArray<Record<string, unknown>>;
        })
      : null;
    const sessions = Array.isArray(listBody?.sessions) ? listBody.sessions : [];
    if (options.isActiveUserWorktree && options.allowDisposableReplace !== true) {
      for (const sess of sessions) {
        if (sess && typeof sess === "object" && !isDisposableFmvSession(sess)) {
          const label = String(sess.name ?? sess.session_id ?? "unknown");
          throw new Error(
            `ACTIVE_USER_SESSION_PROTECTED: refusing to delete non-fmv user session '${label}' on developer worktree without allowDisposableReplace=true.`,
          );
        }
      }
    }
    for (const sess of sessions) {
      if (typeof sess?.session_id === "string" && sess.session_id.trim().length > 0) {
        const delRes = await fetch(
          `${base}/v2/sessions/${encodeURIComponent(sess.session_id.trim())}`,
          {
            method: "DELETE",
            headers: baseHeaders,
          },
        );
        if (!delRes.ok && delRes.status !== 404) {
          throw new Error(
            `Failed to delete session '${sess.session_id}' during empty_workspace seed (HTTP ${delRes.status}).`,
          );
        }
      }
    }

    const verifyEmptyRes = await fetch(`${base}/v2/sessions/current`, {
      method: "GET",
      headers: baseHeaders,
    });
    if (verifyEmptyRes.ok) {
      throw new Error(
        "empty_workspace seed expected 404 on GET /v2/sessions/current after deleting sessions, but an active session remained.",
      );
    }

    return tracker;
  }

  if (options.seed.kind === "python_script") {
    const scriptFullPath = resolveSafePackageFile(options.packageDir, options.seed.script_path);
    const source = readFileSync(scriptFullPath, "utf8");
    const scriptSha256 = createHash("sha256").update(source, "utf8").digest("hex");

    const createRes = await fetch(`${base}/v2/sessions`, {
      method: "POST",
      headers: {
        ...baseHeaders,
        "Content-Type": "application/json",
      },
      body: JSON.stringify(
        resolveSessionCreatePayload(
          options.attemptId,
          options.laneSpec,
          options.allocatedGpuUuid,
          inferBackendFromPythonSeed(source),
        ),
      ),
    });
    if (!createRes.ok) {
      const detail = await createRes.text().catch(() => "");
      throw new Error(
        `Failed to create session via POST /v2/sessions (HTTP ${createRes.status}): ${detail.slice(0, 240)}`,
      );
    }

    const pin = await tracker.refreshFromStatus();
    if (!pin) {
      throw new Error(
        "Session created for python_script seed, but GET /v2/sessions/current/status returned no active session.",
      );
    }

    let scriptBindingId = "session_script";
    let bindingRevision = 0;
    const modelScriptRes = await fetch(`${base}/v2/sessions/current/model/script`, {
      method: "GET",
      headers: {
        ...baseHeaders,
        "x-fullmag-session-scope": formatSessionScopeHeader(pin),
      },
    });
    if (modelScriptRes.ok) {
      const modelScriptText = await modelScriptRes.text();
      const modelScriptBody = modelScriptText
        ? (JSON.parse(modelScriptText) as {
            script_binding_id?: unknown;
            binding_id?: unknown;
            binding_revision?: unknown;
          })
        : null;
      const rawBindingId =
        modelScriptBody?.script_binding_id ?? modelScriptBody?.binding_id;
      if (typeof rawBindingId === "string" && rawBindingId.trim().length > 0) {
        scriptBindingId = rawBindingId.trim();
      }
      if (
        typeof modelScriptBody?.binding_revision === "number" &&
        Number.isFinite(modelScriptBody.binding_revision)
      ) {
        bindingRevision = modelScriptBody.binding_revision;
      }
    } else if (modelScriptRes.status === 404) {
      // Minimal mock fallback when /v2/sessions/current/model/script is not stubbed
      const currentRes = await fetch(`${base}/v2/sessions/current`, {
        method: "GET",
        headers: baseHeaders,
      });
      if (currentRes.ok) {
        const currentText = await currentRes.text();
        const currentBody = currentText
          ? (JSON.parse(currentText) as {
              script?: {
                script_binding_id?: unknown;
                binding_id?: unknown;
                binding_revision?: unknown;
              } | null;
            })
          : null;
        const rawBindingId =
          currentBody?.script?.script_binding_id ?? currentBody?.script?.binding_id;
        if (typeof rawBindingId === "string" && rawBindingId.trim().length > 0) {
          scriptBindingId = rawBindingId.trim();
        }
        if (
          typeof currentBody?.script?.binding_revision === "number" &&
          Number.isFinite(currentBody.script.binding_revision)
        ) {
          bindingRevision = currentBody.script.binding_revision;
        }
      }
    } else {
      const detail = await modelScriptRes.text().catch(() => "");
      throw new Error(
        `Failed to query /v2/sessions/current/model/script for R3 script binding identity (HTTP ${modelScriptRes.status}): ${detail.slice(0, 240)}`,
      );
    }

    const applyHeaders: Record<string, string> = {
      ...baseHeaders,
      "Content-Type": "application/json",
      "x-fullmag-session-scope": formatSessionScopeHeader(pin),
    };
    const effectiveAuthoringPin =
      options.authoringPin ?? process.env.FULLMAG_SCRIPT_AUTHORING_PIN ?? null;
    if (effectiveAuthoringPin && effectiveAuthoringPin.trim().length > 0) {
      applyHeaders["x-fullmag-authoring-pin"] = effectiveAuthoringPin.trim();
    }

    const applyRes = await fetch(`${base}/v2/sessions/current/model/script/apply`, {
      method: "POST",
      headers: applyHeaders,
      body: JSON.stringify({
        source,
        consent: {
          executed_by_user: true,
          script_sha256: scriptSha256,
          script_binding_id: scriptBindingId,
          binding_revision: bindingRevision,
        },
      }),
    });
    if (!applyRes.ok) {
      const detail = await applyRes.text().catch(() => "");
      throw new Error(
        `Failed to apply seed Python script (HTTP ${applyRes.status}): ${detail.slice(0, 300)}`,
      );
    }

    await waitForModelReadinessIfAvailable(base, pin, options.authToken);
    await applyWorkspaceStateIfPresent({
      base,
      packageDir: options.packageDir,
      workspaceStatePath: options.seed.workspace_state_path,
      pin,
      authToken: options.authToken,
    });
    await tracker.refreshFromStatus();
    return tracker;
  }

  // options.seed.kind === "fms_archive"
  const archiveFullPath = resolveSafePackageFile(options.packageDir, options.seed.archive_path);
  const rawArchive = readFileSync(archiveFullPath);
  const fmsBase64 = decodeFmsFixtureToBase64(rawArchive);
  const restoreMode = options.seed.restore_mode ?? "replace_project";

  const createRes = await fetch(`${base}/v2/sessions`, {
    method: "POST",
    headers: {
      ...baseHeaders,
      "Content-Type": "application/json",
    },
    body: JSON.stringify(
      resolveSessionCreatePayload(
        options.attemptId,
        options.laneSpec,
        options.allocatedGpuUuid,
      ),
    ),
  });
  if (!createRes.ok) {
    const detail = await createRes.text().catch(() => "");
    throw new Error(
      `Failed to create session for fms_archive seed (HTTP ${createRes.status}): ${detail.slice(0, 240)}`,
    );
  }

  const initialPin = await tracker.refreshFromStatus();
  if (!initialPin) {
    throw new Error(
      "Session created for fms_archive seed, but GET /v2/sessions/current/status returned no active session.",
    );
  }

  const importRes = await fetch(`${base}/v2/sessions/current/persistence/imports`, {
    method: "POST",
    headers: {
      ...baseHeaders,
      "Content-Type": "application/json",
      "x-fullmag-session-scope": formatSessionScopeHeader(initialPin),
    },
    body: JSON.stringify({
      fms_base64: fmsBase64,
      restore_mode: restoreMode,
    }),
  });
  if (!importRes.ok) {
    const detail = await importRes.text().catch(() => "");
    throw new Error(
      `Failed to import .fms archive into active session (HTTP ${importRes.status}): ${detail.slice(0, 300)}`,
    );
  }

  const updatedPin = await tracker.refreshFromStatus();
  await applyWorkspaceStateIfPresent({
    base,
    packageDir: options.packageDir,
    workspaceStatePath: options.seed.workspace_state_path,
    pin: updatedPin ?? initialPin,
    authToken: options.authToken,
  });
  return tracker;
}

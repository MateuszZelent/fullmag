import { existsSync, lstatSync, mkdirSync, realpathSync, writeFileSync } from "node:fs";
import path from "node:path";

const MAX_FMS_BYTES = 64 * 1024 * 1024; // 64 MiB (Spec §3.2.A, Ruling P3-R5)

export interface CreateAuthenticatedHubClientOptions {
  readonly hubUrl: string;
  readonly token?: string | null;
  readonly fetchImpl?: typeof fetch;
}

export interface HubApiClient {
  readonly hubUrl: string;
  readonly token: string | null;
  buildHeaders(extra?: Readonly<Record<string, string>>): Record<string, string>;
  fetch(pathOrUrl: string, init?: RequestInit): Promise<Response>;
  getJson<T = unknown>(
    pathOrUrl: string,
    extraHeaders?: Readonly<Record<string, string>>,
  ): Promise<T>;
  requestJson<T = unknown>(
    method: "GET" | "POST" | "PUT" | "PATCH" | "DELETE",
    pathOrUrl: string,
    body?: unknown,
    extraHeaders?: Readonly<Record<string, string>>,
  ): Promise<{ readonly status: number; readonly ok: boolean; readonly data: T }>;
}

export interface PullScenarioPackageOptions {
  readonly versionId?: string | null;
}

export interface PullScenarioPackageResult {
  readonly scenario_id: string;
  readonly version_id: string;
  readonly directory: string;
  readonly files: readonly string[];
}

function isPlainRecord(value: unknown): value is Record<string, unknown> {
  return Boolean(value) && typeof value === "object" && !Array.isArray(value);
}

/**
 * Validates a relative package file path fail-closed against path traversal,
 * Windows drive letters, backslashes, null bytes, and intermediate symlinks.
 */
export function resolveSafePulledFilePath(resolvedOutDir: string, rawRelPath: string): {
  readonly normalizedRelPath: string;
  readonly targetPath: string;
} {
  if (typeof rawRelPath !== "string" || rawRelPath.trim().length === 0) {
    throw new Error("UNSAFE_PACKAGE_PATH: relative package file path must be a non-empty string.");
  }
  if (
    rawRelPath.includes("\0") ||
    rawRelPath.includes("\\") ||
    rawRelPath.startsWith("/") ||
    rawRelPath.endsWith("/") ||
    rawRelPath.includes("..") ||
    /^[A-Za-z]:/.test(rawRelPath)
  ) {
    throw new Error(
      `UNSAFE_PACKAGE_PATH: rejected unsafe or path-traversal relative path '${rawRelPath}'.`,
    );
  }

  const segments = rawRelPath.split("/");
  if (segments.some((seg) => seg.length === 0 || seg === "." || seg === "..")) {
    throw new Error(
      `UNSAFE_PACKAGE_PATH: rejected invalid path segments in '${rawRelPath}'.`,
    );
  }

  const normalizedRelPath = segments.join("/");
  const targetPath = path.resolve(resolvedOutDir, ...segments);
  if (!targetPath.startsWith(`${resolvedOutDir}${path.sep}`)) {
    throw new Error(
      `UNSAFE_PACKAGE_PATH: path '${rawRelPath}' escapes target directory '${resolvedOutDir}'.`,
    );
  }

  // Reject any existing symlink along the target path inside resolvedOutDir
  let cursor = resolvedOutDir;
  for (const seg of segments) {
    cursor = path.join(cursor, seg);
    const st = lstatSync(cursor, { throwIfNoEntry: false });
    if (st?.isSymbolicLink()) {
      throw new Error(
        `UNSAFE_PACKAGE_PATH: symlink '${cursor}' is forbidden inside scenario package directory.`,
      );
    }
  }
  if (existsSync(resolvedOutDir) && existsSync(targetPath)) {
    const realRoot = realpathSync(resolvedOutDir);
    const realTarget = realpathSync(targetPath);
    if (!realTarget.startsWith(`${realRoot}${path.sep}`)) {
      throw new Error(
        `UNSAFE_PACKAGE_PATH: resolved realpath '${realTarget}' escapes '${realRoot}'.`,
      );
    }
  }

  return { normalizedRelPath, targetPath };
}

/**
 * Decodes a Hub `.fms` package fixture string (`"base64:<payload>"` per `Ruling P3-R5`)
 * back into raw binary `.fms` archive bytes for writing to disk.
 */
export function decodePulledFmsArchiveBytes(rawContent: string): Buffer {
  const trimmed = rawContent.trim();
  if (trimmed.startsWith("base64:")) {
    const cleanB64 = trimmed.slice("base64:".length).trim();
    const decoded = Buffer.from(cleanB64, "base64");
    if (decoded.byteLength > MAX_FMS_BYTES) {
      throw new Error(
        `FMS_ARCHIVE_TOO_LARGE: decoded .fms archive is ${decoded.byteLength} bytes (limit 64 MiB).`,
      );
    }
    return decoded;
  }
  const utf8Buf = Buffer.from(rawContent, "utf8");
  if (utf8Buf.byteLength > MAX_FMS_BYTES) {
    throw new Error(
      `FMS_ARCHIVE_TOO_LARGE: .fms archive is ${utf8Buf.byteLength} bytes (limit 64 MiB).`,
    );
  }
  return utf8Buf;
}

/**
 * Creates an authenticated FullMagValid Hub HTTP client injecting
 * `Authorization: Bearer <token>` from `options.token ?? process.env.FMV_TOKEN`.
 */
export function createAuthenticatedHubClient(
  options: CreateAuthenticatedHubClientOptions,
): HubApiClient {
  const hubUrl = options.hubUrl.trim().replace(/\/+$/, "");
  if (!hubUrl) {
    throw new Error("HUB_URL_REQUIRED: createAuthenticatedHubClient requires a non-empty hubUrl.");
  }
  const fetchFn = options.fetchImpl ?? globalThis.fetch;
  const rawToken =
    options.token !== undefined && options.token !== null
      ? options.token
      : (process.env.FMV_TOKEN ?? "");
  const resolvedToken = rawToken.trim() || null;

  function resolveUrl(pathOrUrl: string): string {
    if (pathOrUrl.startsWith("http://") || pathOrUrl.startsWith("https://")) {
      return pathOrUrl;
    }
    const suffix = pathOrUrl.startsWith("/") ? pathOrUrl : `/${pathOrUrl}`;
    return `${hubUrl}${suffix}`;
  }

  function buildHeaders(extra?: Readonly<Record<string, string>>): Record<string, string> {
    const headers: Record<string, string> = {
      Accept: "application/json",
    };
    if (extra) {
      for (const [k, v] of Object.entries(extra)) {
        if (v !== undefined) {
          headers[k] = v;
        }
      }
    }
    if (resolvedToken) {
      headers.Authorization = `Bearer ${resolvedToken}`;
    }
    return headers;
  }

  async function clientFetch(pathOrUrl: string, init?: RequestInit): Promise<Response> {
    const callerHeaders: Record<string, string> = {};
    if (init?.headers) {
      const h = new Headers(init.headers);
      h.forEach((value, key) => {
        callerHeaders[key] = value;
      });
    }
    return fetchFn(resolveUrl(pathOrUrl), {
      ...init,
      headers: buildHeaders(callerHeaders),
    });
  }

  async function getJson<T = unknown>(
    pathOrUrl: string,
    extraHeaders?: Readonly<Record<string, string>>,
  ): Promise<T> {
    const res = await clientFetch(pathOrUrl, {
      method: "GET",
      headers: extraHeaders,
    });
    const text = await res.text();
    if (!res.ok) {
      throw new Error(
        `HUB_HTTP_${res.status}: GET ${pathOrUrl} failed: ${text.slice(0, 300)}`,
      );
    }
    return (text.trim() ? JSON.parse(text) : {}) as T;
  }

  async function requestJson<T = unknown>(
    method: "GET" | "POST" | "PUT" | "PATCH" | "DELETE",
    pathOrUrl: string,
    body?: unknown,
    extraHeaders?: Readonly<Record<string, string>>,
  ): Promise<{ readonly status: number; readonly ok: boolean; readonly data: T }> {
    const hasBody = body !== undefined;
    const headers: Record<string, string> = {
      ...(hasBody ? { "Content-Type": "application/json" } : {}),
      ...(extraHeaders ?? {}),
    };
    const res = await clientFetch(pathOrUrl, {
      method,
      headers,
      ...(hasBody ? { body: JSON.stringify(body) } : {}),
    });
    const text = await res.text();
    const data = (text.trim() ? JSON.parse(text) : {}) as T;
    return { status: res.status, ok: res.ok, data };
  }

  return {
    hubUrl,
    token: resolvedToken,
    buildHeaders,
    fetch: clientFetch,
    getJson,
    requestJson,
  };
}

/**
 * Pulls the complete file tree of a scenario's latest (or pinned) version from FullMagValid Hub
 * without ever overwriting `scenario.spec.ts` / `scenario.py` with empty stubs.
 *
 * Supports both:
 * 1) Inline `{ files: Record<string, string> }` bundle maps, and
 * 2) Live Hub API `{ version_id, files: string[] }` + `GET /api/versions/:id/files/:relPath`.
 */
export async function pullScenarioPackage(
  client: HubApiClient,
  scenarioId: string,
  outDir: string,
  options?: PullScenarioPackageOptions,
): Promise<PullScenarioPackageResult> {
  const trimmedScenarioId = scenarioId.trim();
  if (!trimmedScenarioId) {
    throw new Error("SCENARIO_ID_REQUIRED: scenarioId must be non-empty.");
  }

  const resolvedOutDir = path.resolve(outDir);
  if (lstatSync(resolvedOutDir, { throwIfNoEntry: false })?.isSymbolicLink()) {
    throw new Error(
      `UNSAFE_PACKAGE_PATH: target outDir '${resolvedOutDir}' must not be a symbolic link.`,
    );
  }

  let resolvedScenarioId = trimmedScenarioId;
  let versionId = options?.versionId?.trim() || "";

  if (!versionId) {
    const scenarioBody = await client.getJson<Record<string, unknown>>(
      `/api/scenarios/${encodeURIComponent(trimmedScenarioId)}`,
    );
    const scenarioObj = isPlainRecord(scenarioBody.scenario)
      ? scenarioBody.scenario
      : scenarioBody;
    if (typeof scenarioObj.scenario_id === "string" && scenarioObj.scenario_id.trim()) {
      resolvedScenarioId = scenarioObj.scenario_id.trim();
    }
    const latestVerObj = isPlainRecord(scenarioObj.latest_version)
      ? scenarioObj.latest_version
      : null;
    const candidateVersionId =
      typeof scenarioObj.latest_version_id === "string" && scenarioObj.latest_version_id.trim()
        ? scenarioObj.latest_version_id.trim()
        : typeof latestVerObj?.version_id === "string" && latestVerObj.version_id.trim()
          ? latestVerObj.version_id.trim()
          : "";
    if (!candidateVersionId) {
      throw new Error(
        `MISSING_LATEST_VERSION_ID: scenario '${trimmedScenarioId}' has no latest_version_id.`,
      );
    }
    versionId = candidateVersionId;
  }

  const filesBody = await client.getJson<Record<string, unknown>>(
    `/api/versions/${encodeURIComponent(versionId)}/files`,
  );

  const fileContents = new Map<string, { readonly targetPath: string; readonly content: string }>();

  if (Array.isArray(filesBody.files)) {
    // Pass 1: Fail-closed path validation BEFORE any per-file HTTP fetch or disk write
    const validatedEntries: Array<{
      readonly normalizedRelPath: string;
      readonly targetPath: string;
    }> = [];
    for (const rawEntry of filesBody.files) {
      if (typeof rawEntry !== "string") {
        throw new Error("INVALID_VERSION_FILES_RESPONSE: expected string relative paths in files[].");
      }
      validatedEntries.push(resolveSafePulledFilePath(resolvedOutDir, rawEntry));
    }

    for (const entry of validatedEntries) {
      const encodedRel = entry.normalizedRelPath
        .split("/")
        .map((seg) => encodeURIComponent(seg))
        .join("/");
      const singleBody = await client.getJson<Record<string, unknown>>(
        `/api/versions/${encodeURIComponent(versionId)}/files/${encodedRel}`,
      );
      const fileObj = isPlainRecord(singleBody.file) ? singleBody.file : singleBody;
      if (typeof fileObj.content !== "string") {
        throw new Error(
          `INVALID_VERSION_FILE_CONTENT: missing string content for '${entry.normalizedRelPath}'.`,
        );
      }
      fileContents.set(entry.normalizedRelPath, {
        targetPath: entry.targetPath,
        content: fileObj.content,
      });
    }
  } else if (isPlainRecord(filesBody.files)) {
    // Pass 1: Validate EVERY key fail-closed BEFORE creating directories or writing any file
    for (const [rawRelPath, rawContent] of Object.entries(filesBody.files)) {
      if (typeof rawContent !== "string") {
        throw new Error(
          `INVALID_VERSION_FILE_CONTENT: expected string content for '${rawRelPath}'.`,
        );
      }
      const { normalizedRelPath, targetPath } = resolveSafePulledFilePath(
        resolvedOutDir,
        rawRelPath,
      );
      fileContents.set(normalizedRelPath, { targetPath, content: rawContent });
    }
  } else {
    throw new Error(
      `INVALID_VERSION_FILES_RESPONSE: GET /api/versions/${versionId}/files returned unexpected payload.`,
    );
  }

  // Pass 2: Deterministic disk write (decoding base64: .fms archives per Ruling P3-R5)
  mkdirSync(resolvedOutDir, { recursive: true });
  const sortedPaths = [...fileContents.keys()].sort();
  for (const relPath of sortedPaths) {
    const item = fileContents.get(relPath)!;
    mkdirSync(path.dirname(item.targetPath), { recursive: true });
    if (relPath.toLowerCase().endsWith(".fms")) {
      writeFileSync(item.targetPath, decodePulledFmsArchiveBytes(item.content));
    } else {
      writeFileSync(item.targetPath, item.content, "utf8");
    }
  }

  return {
    scenario_id: resolvedScenarioId,
    version_id: versionId,
    directory: resolvedOutDir,
    files: sortedPaths,
  };
}

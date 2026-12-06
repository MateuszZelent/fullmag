const DEFAULT_NODE_API_BASE = "http://localhost";
const DEFAULT_DEVELOPMENT_API_BASE = "http://localhost:8081";

const PUBLIC_DEV_PROXY_HOSTS = new Set([
  "fullmag.amucontainers.orion.zfns.eu.org",
]);

const API_BASE_ENV_KEYS = [
  "NEXT_PUBLIC_CONTROL_ROOM_API_BASE_URL",
  "NEXT_PUBLIC_RUNTIME_HTTP_BASE",
  "NEXT_PUBLIC_API_URL",
  "NEXT_PUBLIC_FULLMAG_API_URL",
] as const;

interface BrowserFullmagConfig {
  readonly apiBase?: unknown;
  readonly controlRoomApiBase?: unknown;
  readonly runtimeHttpBase?: unknown;
}

interface WindowLocationLike {
  readonly host: string;
  readonly origin: string;
  readonly protocol: string;
}

interface ControlRoomApiRuntimeSource {
  readonly env?: Record<string, unknown>;
  readonly windowConfig?: BrowserFullmagConfig;
  readonly windowLocation?: WindowLocationLike;
}

export function normalizeControlRoomApiBase(value: unknown): string | null {
  if (typeof value !== "string") {
    return null;
  }

  const trimmed = value.trim();
  if (!trimmed) {
    return null;
  }

  const withoutTrailingSlash = trimmed.replace(/\/+$/, "");

  try {
    const url = new URL(withoutTrailingSlash);
    if (url.pathname === "/v2" || url.pathname.endsWith("/v2")) {
      url.pathname = url.pathname.slice(0, -"/v2".length) || "/";
      return url.toString().replace(/\/+$/, "");
    }
  } catch {
    return withoutTrailingSlash;
  }

  return withoutTrailingSlash;
}

const normalizeApiBase = normalizeControlRoomApiBase;

const SESSION_CURRENT_PREFIX = "/v2/sessions/current";
const EXPLICIT_SESSION_PATH_RE = /^(\/v2\/sessions\/)([^/?#]+)(.*)$/;

export function rewriteSessionScopedApiPath(
  path: string,
  sessionId: string | null | undefined,
): string {
  const normalizedSessionId = sessionId?.trim();
  if (!normalizedSessionId || normalizedSessionId === "current") {
    return path;
  }
  if (
    path === SESSION_CURRENT_PREFIX ||
    path.startsWith(`${SESSION_CURRENT_PREFIX}/`) ||
    path.startsWith(`${SESSION_CURRENT_PREFIX}?`)
  ) {
    const suffix = path.slice(SESSION_CURRENT_PREFIX.length);
    return `/v2/sessions/${encodeURIComponent(normalizedSessionId)}${suffix}`;
  }
  return path;
}

export function canonicalizeSessionResourcePath(path: string): string {
  const match = EXPLICIT_SESSION_PATH_RE.exec(path);
  if (!match) {
    return path;
  }
  const segment = match[2];
  if (segment === "current" || segment === "previews") {
    return path;
  }
  return `${SESSION_CURRENT_PREFIX}${match[3]}`;
}

export function canonicalizeApiDiagnosticPath(rawPath: string): string {
  const withoutQuery = rawPath.split("?", 1)[0] ?? rawPath;
  const v2Index = withoutQuery.indexOf("/v2/");
  const apiPath = v2Index >= 0 ? withoutQuery.slice(v2Index) : withoutQuery;
  return canonicalizeSessionResourcePath(apiPath);
}

export function sessionEventsWsPath(sessionId?: string | null): string {
  return rewriteSessionScopedApiPath("/v2/sessions/current/events/ws", sessionId);
}

export function joinControlRoomApiUrl(
  apiBaseUrl: string,
  path: string,
  fallbackOrigin?: string,
): string | null {
  const normalizedBase = normalizeApiBase(apiBaseUrl);
  const origin =
    fallbackOrigin ??
    (typeof window !== "undefined" ? window.location.origin : DEFAULT_NODE_API_BASE);

  if (!normalizedBase) {
    return null;
  }

  try {
    const pathSuffix = path.startsWith("/") ? path : `/${path}`;
    const url = new URL(`${normalizedBase}${pathSuffix}`, origin);
    return url.toString();
  } catch {
    return null;
  }
}

function defaultRuntimeSource(): ControlRoomApiRuntimeSource {
  const maybeWindow =
    typeof window !== "undefined"
      ? (window as Window & { __FULLMAG_CONFIG__?: BrowserFullmagConfig })
      : null;

  return {
    env: {
      NODE_ENV: process.env.NODE_ENV,
      NEXT_PUBLIC_API_URL: process.env.NEXT_PUBLIC_API_URL,
      NEXT_PUBLIC_CONTROL_ROOM_API_BASE_URL:
        process.env.NEXT_PUBLIC_CONTROL_ROOM_API_BASE_URL,
      NEXT_PUBLIC_FULLMAG_API_URL: process.env.NEXT_PUBLIC_FULLMAG_API_URL,
      NEXT_PUBLIC_RUNTIME_HTTP_BASE: process.env.NEXT_PUBLIC_RUNTIME_HTTP_BASE,
    },
    windowConfig: maybeWindow?.__FULLMAG_CONFIG__,
    windowLocation: maybeWindow?.location,
  };
}

function configuredBaseFromEnv(
  env: Record<string, unknown> | undefined,
): string | null {
  if (!env) {
    return null;
  }

  for (const key of API_BASE_ENV_KEYS) {
    const normalized = normalizeApiBase(env[key]);
    if (normalized) {
      return normalized;
    }
  }

  return null;
}

function configuredBaseFromWindow(
  config: BrowserFullmagConfig | undefined,
): string | null {
  if (!config) {
    return null;
  }

  return (
    normalizeApiBase(config.controlRoomApiBase) ??
    normalizeApiBase(config.runtimeHttpBase) ??
    normalizeApiBase(config.apiBase)
  );
}

function configuredDevelopmentBase(
  env: Record<string, unknown> | undefined,
): string | null {
  return env?.NODE_ENV === "development" ? DEFAULT_DEVELOPMENT_API_BASE : null;
}

function configuredPublicDevProxyBase(
  location: WindowLocationLike | undefined,
): string | null {
  if (!location) {
    return null;
  }

  try {
    const url = new URL(location.origin);
    if (!PUBLIC_DEV_PROXY_HOSTS.has(url.hostname)) {
      return null;
    }

    return normalizeApiBase(url.origin);
  } catch {
    return null;
  }
}

function configuredLocalControlRoomProxyBase(
  location: WindowLocationLike | undefined,
): string | null {
  if (!location) {
    return null;
  }

  try {
    const url = new URL(location.origin);
    if (!localHostnames.has(url.hostname)) {
      return null;
    }
    if (!url.port) {
      return null;
    }

    return normalizeApiBase(url.origin);
  } catch {
    return null;
  }
}

const localHostnames = new Set(["localhost", "127.0.0.1", "::1", "[::1]"]);

type WindowTauriInvokeFn = <T>(
  command: string,
  args?: Record<string, unknown>,
) => Promise<T>;

interface LocalBridgeProbeRecord {
  readonly invoke: WindowTauriInvokeFn;
  readonly origin: string;
  status: "pending" | "bridged" | "unbridged";
  readonly promise: Promise<string | null>;
}

let bridgedDesktopOrigin: string | null = null;
let localBridgeProbeInvoke: WindowTauriInvokeFn | null = null;
let localBridgeProbes = new Map<string, LocalBridgeProbeRecord>();
let localBridgeProbeGeneration = 0;
const bridgedDesktopOriginListeners = new Set<() => void>();

function notifyBridgedDesktopOriginListeners(): void {
  for (const listener of bridgedDesktopOriginListeners) {
    listener();
  }
}

export function sameControlRoomApiOrigin(a: string, b: string): boolean {
  try {
    const urlA = new URL(a);
    const urlB = new URL(b);
    return (
      urlA.protocol === urlB.protocol &&
      urlA.hostname.toLowerCase() === urlB.hostname.toLowerCase() &&
      urlA.port === urlB.port
    );
  } catch {
    return false;
  }
}

/**
 * Compares two Control Room API deployment base URLs strictly, including
 * scheme, hostname, port, and normalized reverse-proxy path prefix (so
 * `https://proxy.example/team-a` and `https://proxy.example/team-b` never
 * share credentials or instance pins).
 */
export function sameControlRoomApiBaseUrl(a: string, b: string): boolean {
  const normalizedA = normalizeControlRoomApiBase(a);
  const normalizedB = normalizeControlRoomApiBase(b);
  if (!normalizedA || !normalizedB) {
    return false;
  }
  try {
    const urlA = new URL(normalizedA);
    const urlB = new URL(normalizedB);
    const pathA = urlA.pathname.replace(/\/+$/, "");
    const pathB = urlB.pathname.replace(/\/+$/, "");
    return (
      urlA.protocol === urlB.protocol &&
      urlA.hostname.toLowerCase() === urlB.hostname.toLowerCase() &&
      urlA.port === urlB.port &&
      pathA === pathB &&
      urlA.search === urlB.search &&
      urlA.hash === urlB.hash
    );
  } catch {
    return false;
  }
}

function requestUrlMatchesApiBase(requestUrl: string, apiBaseUrl: string): boolean {
  const normalizedBase = normalizeControlRoomApiBase(apiBaseUrl);
  if (!normalizedBase) {
    return false;
  }
  try {
    const req = new URL(requestUrl);
    const base = new URL(normalizedBase);
    if (
      req.protocol !== base.protocol ||
      req.hostname.toLowerCase() !== base.hostname.toLowerCase() ||
      req.port !== base.port
    ) {
      return false;
    }
    const basePath = base.pathname.replace(/\/+$/, "");
    if (!basePath) {
      return true;
    }
    return req.pathname === basePath || req.pathname.startsWith(`${basePath}/`);
  } catch {
    return false;
  }
}

function getWindowTauriInvoke(): WindowTauriInvokeFn | null {
  if (typeof window === "undefined") {
    return null;
  }
  const maybeTauri = (
    window as Window & {
      __TAURI__?: { core?: { invoke?: WindowTauriInvokeFn } };
    }
  ).__TAURI__;
  return typeof maybeTauri?.core?.invoke === "function"
    ? maybeTauri.core.invoke
    : null;
}

function normalizeHttpOrigin(raw: string): string | null {
  try {
    const parsed = new URL(raw);
    if (parsed.protocol === "http:" || parsed.protocol === "https:") {
      return parsed.origin;
    }
  } catch {
    return null;
  }
  return null;
}

function detectTauriLoopbackIpOrigin(): string | null {
  if (typeof window === "undefined" || !getWindowTauriInvoke()) {
    return null;
  }
  const origin = window.location?.origin;
  if (!origin || origin === "null") {
    return null;
  }
  try {
    const parsed = new URL(origin);
    if (
      (parsed.protocol === "http:" || parsed.protocol === "https:") &&
      parsed.hostname.toLowerCase() === "127.0.0.1"
    ) {
      return parsed.origin;
    }
  } catch {
    return null;
  }
  return null;
}

function invokeLocalBridgeCapability(
  invoke: WindowTauriInvokeFn,
  origin: string,
): Promise<unknown> {
  try {
    return Promise.resolve(
      invoke<unknown>("local_window_bridge_capability", {
        targetApiBase: origin,
      }),
    );
  } catch (error) {
    return Promise.reject(error);
  }
}

function startLocalBridgeProbe(
  invoke: WindowTauriInvokeFn,
  targetApiBase: string,
): LocalBridgeProbeRecord {
  const origin = normalizeHttpOrigin(targetApiBase) ?? targetApiBase;
  if (localBridgeProbeInvoke !== invoke) {
    localBridgeProbeInvoke = invoke;
    localBridgeProbes = new Map();
  }
  const existing = localBridgeProbes.get(origin);
  if (existing) {
    return existing;
  }
  const generation = localBridgeProbeGeneration;
  const record: LocalBridgeProbeRecord = {
    invoke,
    origin,
    status: "pending",
    promise: invokeLocalBridgeCapability(invoke, origin)
      .then((value) => {
        const token =
          typeof value === "string" && value.trim().length > 0
            ? value.trim()
            : null;
        if (
          generation === localBridgeProbeGeneration &&
          localBridgeProbeInvoke === invoke &&
          localBridgeProbes.get(origin) === record
        ) {
          record.status = token ? "bridged" : "unbridged";
          if (token) {
            setBridgedDesktopOrigin(origin);
          } else {
            notifyBridgedDesktopOriginListeners();
          }
        }
        return token;
      })
      .catch(() => {
        if (
          generation === localBridgeProbeGeneration &&
          localBridgeProbeInvoke === invoke &&
          localBridgeProbes.get(origin) === record
        ) {
          record.status = "unbridged";
          notifyBridgedDesktopOriginListeners();
        }
        return null;
      }),
  };
  localBridgeProbes.set(origin, record);
  return record;
}

/**
 * Resolves the exact-origin Tauri `local_window_bridge_capability` token for
 * `targetApiBase` (deduplicated per `(invoke, origin)` in memory only; never
 * persisted to storage, cookies, or URLs).
 */
export function resolveLocalWindowBridgeCapability(
  targetApiBase: string,
): Promise<string | null> {
  const invoke = getWindowTauriInvoke();
  if (!invoke) {
    return Promise.resolve(null);
  }
  const origin = normalizeHttpOrigin(targetApiBase);
  if (!origin) {
    return Promise.resolve(null);
  }
  try {
    const parsed = new URL(origin);
    if (!localHostnames.has(parsed.hostname.toLowerCase())) {
      return Promise.resolve(null);
    }
  } catch {
    return Promise.resolve(null);
  }
  return startLocalBridgeProbe(invoke, origin).promise;
}

/**
 * Awaits any pending eager Tauri `127.0.0.1` bridge probe and returns the
 * confirmed bridged desktop origin (or `null` when unbridged or outside Tauri).
 */
export async function awaitLocalBridgeProbe(): Promise<string | null> {
  if (bridgedDesktopOrigin !== null) {
    return bridgedDesktopOrigin;
  }
  const candidateOrigin = detectTauriLoopbackIpOrigin();
  const invoke = getWindowTauriInvoke();
  if (!candidateOrigin || !invoke) {
    return null;
  }
  const record = startLocalBridgeProbe(invoke, candidateOrigin);
  await record.promise;
  return getBridgedDesktopOrigin();
}

/**
 * Records the exact `http://127.0.0.1:<port>` origin of the active Tauri
 * `LocalAuthorizedWindowBridge` once `local_window_bridge_capability` confirms
 * the window is bridged. Kept strictly in memory (never persisted).
 */
export function setBridgedDesktopOrigin(origin: string | null): void {
  const normalized = origin !== null ? normalizeHttpOrigin(origin) : null;
  if (bridgedDesktopOrigin === normalized) {
    return;
  }
  bridgedDesktopOrigin = normalized;
  notifyBridgedDesktopOriginListeners();
}

/**
 * Returns the active desktop bridge origin. Inside a Tauri window loaded on
 * `127.0.0.1`, starts an eager `local_window_bridge_capability` probe and
 * fails closed (returns `window.location.origin`) while the probe is pending;
 * clears back to `null` only after the probe confirms the window is unbridged.
 */
export function getBridgedDesktopOrigin(): string | null {
  if (bridgedDesktopOrigin !== null) {
    return bridgedDesktopOrigin;
  }
  const candidateOrigin = detectTauriLoopbackIpOrigin();
  const invoke = getWindowTauriInvoke();
  if (!candidateOrigin || !invoke) {
    return null;
  }
  const record = startLocalBridgeProbe(invoke, candidateOrigin);
  if (record.status === "unbridged") {
    return null;
  }
  return candidateOrigin;
}

export function subscribeBridgedDesktopOrigin(listener: () => void): () => void {
  bridgedDesktopOriginListeners.add(listener);
  return () => {
    bridgedDesktopOriginListeners.delete(listener);
  };
}

export function resetBridgedDesktopOriginForTests(): void {
  const hadState =
    bridgedDesktopOrigin !== null ||
    localBridgeProbeInvoke !== null ||
    localBridgeProbes.size > 0;
  bridgedDesktopOrigin = null;
  localBridgeProbeInvoke = null;
  localBridgeProbes = new Map();
  localBridgeProbeGeneration += 1;
  if (hadState) {
    notifyBridgedDesktopOriginListeners();
  }
}

/**
 * Wraps `fetch` for kernel/OpenAPI transports so exact-origin local bridge
 * capability tokens (or explicit remote Bearer tokens) and credentials modes
 * are applied consistently without calling raw `fetch` outside `src/kernel/api`.
 */
export function createAuthenticatedApiFetch(options: {
  readonly baseUrl: string;
  readonly credentialsMode?: RequestCredentials;
  readonly fetchImpl?: typeof globalThis.fetch;
  readonly resolveAuthToken: () => Promise<string | null>;
  readonly requireExactOriginForResolvedToken?: boolean;
}): typeof globalThis.fetch {
  return async (input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
    const baseFetch = options.fetchImpl ?? globalThis.fetch;
    const isRequest = typeof Request !== "undefined" && input instanceof Request;
    const requestUrl =
      typeof input === "string"
        ? input
        : input instanceof URL
          ? input.toString()
          : input.url;
    const method = init?.method ?? (isRequest ? input.method : "GET");
    let body = init?.body;
    if (
      isRequest &&
      body === undefined &&
      method !== "GET" &&
      method !== "HEAD" &&
      input.body != null
    ) {
      body = await input.clone().arrayBuffer();
    }
    const headers = new Headers(isRequest ? input.headers : undefined);
    if (init?.headers) {
      new Headers(init.headers).forEach((value, key) => {
        headers.set(key, value);
      });
    }
    const token = await options.resolveAuthToken();
    if (token && !headers.has("authorization")) {
      const targetMatches =
        !options.requireExactOriginForResolvedToken ||
        requestUrlMatchesApiBase(requestUrl, options.baseUrl);
      if (targetMatches) {
        headers.set("Authorization", `Bearer ${token}`);
      }
    }
    const credentials =
      init?.credentials ??
      options.credentialsMode ??
      (isRequest ? input.credentials : undefined);
    if (isRequest) {
      return baseFetch(requestUrl, {
        ...init,
        ...(body !== undefined ? { body } : {}),
        cache: init?.cache ?? input.cache,
        ...(credentials !== undefined ? { credentials } : {}),
        headers,
        method,
        signal: init?.signal ?? input.signal,
      });
    }
    return baseFetch(input, {
      ...init,
      ...(credentials !== undefined ? { credentials } : {}),
      headers,
    });
  };
}

// Eagerly start the fail-closed bridge probe on Tauri 127.0.0.1 startup so
// remote backend hydration or dialogs opened before any REST call see the guard.
if (detectTauriLoopbackIpOrigin() !== null) {
  getBridgedDesktopOrigin();
}

export function resolveControlRoomApiBase(
  source: ControlRoomApiRuntimeSource = defaultRuntimeSource(),
): string {
  return (
    configuredBaseFromWindow(source.windowConfig) ??
    configuredPublicDevProxyBase(source.windowLocation) ??
    configuredBaseFromEnv(source.env) ??
    configuredLocalControlRoomProxyBase(source.windowLocation) ??
    configuredDevelopmentBase(source.env) ??
    normalizeApiBase(source.windowLocation?.origin) ??
    DEFAULT_NODE_API_BASE
  );
}

export type RemoteBackendUrlParseResult =
  | { readonly ok: true; readonly normalizedBaseUrl: string }
  | { readonly ok: false; readonly error: string };

export interface RemoteBackendUrlParseOptions {
  readonly hasAuthToken?: boolean;
  readonly useCredentials?: boolean;
  /**
   * Optional override for the active desktop bridge origin (used in tests).
   * Defaults to the in-memory origin recorded via `setBridgedDesktopOrigin`.
   */
  readonly bridgedDesktopOrigin?: string | null;
}

export function parseRemoteBackendUrl(
  raw: string,
  options: RemoteBackendUrlParseOptions = {},
): RemoteBackendUrlParseResult {
  const trimmed = raw.trim();
  if (!trimmed) {
    return {
      ok: false,
      error: "Enter a valid HTTP or HTTPS backend URL (e.g. https://host/prefix or http://localhost:8081).",
    };
  }

  let parsed: URL;
  try {
    parsed = new URL(trimmed);
  } catch {
    return {
      ok: false,
      error: "Backend URL must be a valid absolute http:// or https:// URL.",
    };
  }

  if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
    return {
      ok: false,
      error: "Backend URL must use http:// or https://.",
    };
  }

  if (parsed.username || parsed.password) {
    return {
      ok: false,
      error: "Backend URL must not include embedded credentials (username or password).",
    };
  }

  if (parsed.search) {
    return {
      ok: false,
      error: "Backend URL must not include a query string.",
    };
  }

  if (parsed.hash) {
    return {
      ok: false,
      error: "Backend URL must not include a URL fragment (#...).",
    };
  }

  const hostname = parsed.hostname.toLowerCase();
  const isLoopback = localHostnames.has(hostname);
  const effectiveBridgedOrigin =
    options.bridgedDesktopOrigin !== undefined
      ? options.bridgedDesktopOrigin
      : getBridgedDesktopOrigin();
  if (effectiveBridgedOrigin) {
    try {
      const bridged = new URL(effectiveBridgedOrigin);
      if (bridged.hostname.toLowerCase() === "127.0.0.1" && hostname === "127.0.0.1") {
        const portSuffix = parsed.port ? `:${parsed.port}` : "";
        const suggestedOrigin = `${parsed.protocol}//localhost${portSuffix}`;
        return {
          ok: false,
          error: `Remote backends on 127.0.0.1 share WebView cookies with the local desktop bridge. Use ${suggestedOrigin} instead.`,
        };
      }
    } catch {
      // Ignore malformed bridged origin override.
    }
  }
  if ((options.hasAuthToken || options.useCredentials) && parsed.protocol !== "https:" && !isLoopback) {
    return {
      ok: false,
      error: options.hasAuthToken && options.useCredentials
        ? "Bearer auth tokens and OAuth cookies require https:// for non-localhost remote backends."
        : options.useCredentials
          ? "OAuth cookies (credentials: include) require https:// for non-localhost remote backends."
          : "Bearer auth tokens require https:// for non-localhost remote backends.",
    };
  }

  let pathname = parsed.pathname.replace(/\/+$/, "");
  if (pathname === "/v2" || pathname.endsWith("/v2")) {
    pathname = pathname.slice(0, -"/v2".length).replace(/\/+$/, "");
  }
  const normalizedBaseUrl = `${parsed.origin}${pathname}`;
  return { ok: true, normalizedBaseUrl };
}

export function previewRemoteSessionStatusUrl(
  apiBaseUrl: string,
  options: RemoteBackendUrlParseOptions = {},
): string {
  const parsed = parseRemoteBackendUrl(apiBaseUrl, options);
  if (!parsed.ok) {
    return "<baseUrl>/v2/sessions/{session_id}/status";
  }
  return `${parsed.normalizedBaseUrl}/v2/sessions/{session_id}/status`;
}

export function resolveControlRoomWebSocketUrl(
  apiBaseUrl: string,
  path: string,
  fallbackOrigin?: string,
): string | null {
  const joined = joinControlRoomApiUrl(apiBaseUrl, path, fallbackOrigin);
  if (!joined) {
    return null;
  }

  try {
    const url = new URL(joined);
    url.protocol = url.protocol === "https:" ? "wss:" : "ws:";
    return url.toString();
  } catch {
    return null;
  }
}

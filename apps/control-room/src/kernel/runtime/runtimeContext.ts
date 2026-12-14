import type {
  PublicRuntimeContextResource,
  RequestOptions,
  RuntimeContextCapabilities,
  RuntimeContextResource,
  ServerDeploymentMode,
} from "../api/apiTypes";
import { ControlRoomApiError } from "../api/ControlRoomApi";

export type ResolvedServerMode = ServerDeploymentMode | "unknown";

export type RuntimeContextStatus =
  | "idle"
  | "loading"
  | "ready"
  | "auth_required"
  | "error";

export interface ResolvedRuntimeContext {
  readonly serverMode: ResolvedServerMode;
  readonly isExplicitRemote: boolean;
  readonly isLoopbackApiBase: boolean;
  readonly isLoopbackWindowOrigin: boolean;
  readonly hasTauriBridge: boolean;
  readonly hostname: string | null;
  readonly platformOs: string | null;
  readonly pathSeparator: "/" | "\\";
  readonly dataRoot: string | null;
  readonly extraDataRoots: readonly string[];
  readonly browseRootLocked: boolean;
  readonly maxUploadBytes: number;
  readonly maxTextReadBytes: number;
  readonly staticUiEnabled: boolean;
  readonly authRequired: boolean;
  readonly authenticated: boolean;
  readonly authError: string | null;
  readonly capabilities: RuntimeContextCapabilities;
  readonly status: RuntimeContextStatus;
  readonly error: string | null;
}

export interface RuntimeContextApiClient {
  getBaseUrl(): string;
  getAuthToken(): string | null;
  setAuthToken(token: string | null): void;
  readonly platform: {
    getPublicContext(options?: RequestOptions): Promise<PublicRuntimeContextResource>;
    getRuntimeContext(options?: RequestOptions): Promise<RuntimeContextResource>;
  };
}

export interface RuntimeContextControllerOptions {
  readonly api: RuntimeContextApiClient;
  readonly isExplicitRemote: boolean;
  readonly hasTauriBridge?: boolean;
  readonly windowOrigin?: string | null;
  readonly sessionStorage?: Pick<Storage, "getItem" | "setItem" | "removeItem"> | null;
}

const LOOPBACK_HOSTNAMES = new Set(["localhost", "127.0.0.1", "::1", "[::1]"]);
const SAME_ORIGIN_TOKEN_STORAGE_PREFIX = "fullmag.remote.session_token.v1::";
const DEFAULT_MAX_UPLOAD_BYTES = 512 * 1024 * 1024;
const DEFAULT_MAX_TEXT_READ_BYTES = 2 * 1024 * 1024;

export const DEFAULT_RUNTIME_CAPABILITIES: RuntimeContextCapabilities = Object.freeze({
  multipart_upload: false,
  server_file_browser: false,
  server_project_io: false,
  session_files: false,
  streaming_download: false,
});

export const DEFAULT_SERVER_RUNTIME_CONTEXT: ResolvedRuntimeContext = Object.freeze({
  authError: null,
  authRequired: false,
  authenticated: false,
  browseRootLocked: true,
  capabilities: DEFAULT_RUNTIME_CAPABILITIES,
  dataRoot: null,
  error: null,
  extraDataRoots: Object.freeze([]),
  hasTauriBridge: false,
  hostname: null,
  isExplicitRemote: false,
  isLoopbackApiBase: true,
  isLoopbackWindowOrigin: true,
  maxTextReadBytes: DEFAULT_MAX_TEXT_READ_BYTES,
  maxUploadBytes: DEFAULT_MAX_UPLOAD_BYTES,
  pathSeparator: "/",
  platformOs: null,
  serverMode: "unknown",
  staticUiEnabled: false,
  status: "idle",
});

/**
 * Returns `true` strictly for HTTP(S) URLs pointing to a loopback address
 * (`localhost`, `127.0.0.1`, `::1`).
 */
export function isLoopbackHostUrl(rawUrl: string | null | undefined): boolean {
  if (!rawUrl) return false;
  try {
    const parsed = new URL(rawUrl);
    if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
      return false;
    }
    return LOOPBACK_HOSTNAMES.has(parsed.hostname.toLowerCase());
  } catch {
    return false;
  }
}

/**
 * Fail-closed gate for Tauri desktop native filesystem / dialog IPC.
 *
 * Returns `true` ONLY when all four conditions hold simultaneously:
 * 1. Running inside the Tauri desktop shell (`hasTauriBridge`)
 * 2. Not an explicit remote backend tab (`!isExplicitRemote`)
 * 3. API base URL is loopback (`isLoopbackApiBase`)
 * 4. Backend explicitly confirmed `serverMode === "local"`
 */
export function canUseLocalDesktopFs(
  ctx: Pick<
    ResolvedRuntimeContext,
    "hasTauriBridge" | "isExplicitRemote" | "isLoopbackApiBase" | "serverMode"
  >,
): boolean {
  return (
    ctx.hasTauriBridge &&
    !ctx.isExplicitRemote &&
    ctx.isLoopbackApiBase &&
    ctx.serverMode === "local"
  );
}

/**
 * Returns `true` when the active session targets a remote (or non-loopback)
 * backend, including remote tabs tunneled over localhost SSH port forwarding.
 */
export function isRemoteBackend(
  ctx: Pick<
    ResolvedRuntimeContext,
    "isExplicitRemote" | "isLoopbackApiBase" | "isLoopbackWindowOrigin" | "serverMode"
  >,
): boolean {
  return (
    ctx.isExplicitRemote ||
    ctx.serverMode === "remote" ||
    ctx.serverMode === "remote-controlled" ||
    !ctx.isLoopbackApiBase ||
    !ctx.isLoopbackWindowOrigin
  );
}

/**
 * Returns `true` when the same-origin `RemoteAuthGate` should block normal
 * workspace startup and prompt for a session-scoped Bearer token.
 */
export function needsSameOriginAuthGate(
  ctx: Pick<
    ResolvedRuntimeContext,
    "isExplicitRemote" | "authRequired" | "authenticated"
  >,
): boolean {
  return !ctx.isExplicitRemote && ctx.authRequired && !ctx.authenticated;
}

export function sameOriginSessionTokenStorageKey(origin: string): string {
  return `${SAME_ORIGIN_TOKEN_STORAGE_PREFIX}${origin}`;
}

function detectTauriBridge(): boolean {
  if (typeof window === "undefined") return false;
  const win = window as Window & {
    __TAURI__?: { core?: { invoke?: unknown } };
  };
  return typeof win.__TAURI__?.core?.invoke === "function";
}

function detectWindowOrigin(): string | null {
  if (typeof window === "undefined") return null;
  const origin = window.location?.origin;
  return origin && origin !== "null" ? origin : null;
}

function detectSessionStorage(): Pick<
  Storage,
  "getItem" | "setItem" | "removeItem"
> | null {
  if (typeof window === "undefined") return null;
  try {
    return window.sessionStorage;
  } catch {
    return null;
  }
}

function normalizePathSeparator(value: string | null | undefined): "/" | "\\" {
  return value === "\\" ? "\\" : "/";
}

function isAbortError(error: unknown): boolean {
  return (
    (error instanceof DOMException && error.name === "AbortError") ||
    (error instanceof Error && error.name === "AbortError")
  );
}

function errorMessage(error: unknown, fallback: string): string {
  if (error instanceof Error && error.message.trim().length > 0) {
    return error.message;
  }
  return fallback;
}

export class RuntimeContextController {
  private readonly api: RuntimeContextApiClient;
  private readonly isExplicitRemote: boolean;
  private readonly originKey: string | null;
  private readonly storage: Pick<
    Storage,
    "getItem" | "setItem" | "removeItem"
  > | null;
  private readonly serverSnapshot: ResolvedRuntimeContext;
  private snapshot: ResolvedRuntimeContext;
  private readonly listeners = new Set<() => void>();
  private generation = 0;

  constructor(options: RuntimeContextControllerOptions) {
    this.api = options.api;
    this.isExplicitRemote = options.isExplicitRemote;
    const windowOrigin =
      options.windowOrigin !== undefined
        ? options.windowOrigin
        : detectWindowOrigin();
    this.originKey = windowOrigin
      ? sameOriginSessionTokenStorageKey(windowOrigin)
      : null;
    this.storage =
      options.sessionStorage !== undefined
        ? options.sessionStorage
        : detectSessionStorage();

    const hasTauriBridge =
      options.hasTauriBridge !== undefined
        ? options.hasTauriBridge
        : detectTauriBridge();
    const isLoopbackBase = isLoopbackHostUrl(this.api.getBaseUrl());
    const isLoopbackOrigin = windowOrigin
      ? isLoopbackHostUrl(windowOrigin)
      : true;

    // Restore same-origin tab token from sessionStorage (never localStorage).
    if (!this.isExplicitRemote && !this.api.getAuthToken()) {
      const storedToken = this.readStoredToken();
      if (storedToken) {
        this.api.setAuthToken(storedToken);
      }
    }

    const baseSnapshot: ResolvedRuntimeContext = Object.freeze({
      ...DEFAULT_SERVER_RUNTIME_CONTEXT,
      hasTauriBridge,
      isExplicitRemote: this.isExplicitRemote,
      isLoopbackApiBase: isLoopbackBase,
      isLoopbackWindowOrigin: isLoopbackOrigin,
    });
    this.serverSnapshot = baseSnapshot;
    this.snapshot = baseSnapshot;
  }

  getSnapshot = (): ResolvedRuntimeContext => this.snapshot;

  getServerSnapshot = (): ResolvedRuntimeContext => this.serverSnapshot;

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  /**
   * Two-step runtime discovery:
   * 1. Queries unauthenticated public context (`getPublicContext`)
   * 2. If unauthenticated access is permitted or a token is already loaded,
   *    fetches full runtime capabilities (`getRuntimeContext`).
   */
  async refresh(signal?: AbortSignal): Promise<ResolvedRuntimeContext> {
    const requestGeneration = ++this.generation;
    this.updateSnapshot({
      authError: null,
      error: null,
      status: "loading",
    });

    try {
      const publicCtx = await this.api.platform.getPublicContext({
        priority: "high",
        signal,
      });
      if (requestGeneration !== this.generation || signal?.aborted) {
        return this.snapshot;
      }

      const publicPatch: Partial<ResolvedRuntimeContext> = {
        authRequired: publicCtx.auth_required,
        serverMode: publicCtx.server_mode,
        staticUiEnabled: publicCtx.static_ui_enabled,
      };

      if (
        publicCtx.auth_required &&
        !this.isExplicitRemote &&
        !this.api.getAuthToken()
      ) {
        this.updateSnapshot({
          ...publicPatch,
          authError: null,
          authenticated: false,
          error: null,
          status: "auth_required",
        });
        return this.snapshot;
      }

      this.updateSnapshot(publicPatch);
      return await this.fetchFullRuntimeContext(requestGeneration, signal);
    } catch (error) {
      if (requestGeneration !== this.generation || isAbortError(error)) {
        return this.snapshot;
      }
      if (
        error instanceof ControlRoomApiError &&
        (error.status === 401 || error.status === 403)
      ) {
        this.handleAuthFailure(error);
        return this.snapshot;
      }
      this.updateSnapshot({
        error: errorMessage(error, "Failed to discover server runtime context."),
        status: "error",
      });
      return this.snapshot;
    }
  }

  /**
   * Validates a user-entered Bearer token against `GET /v2/platform/runtime-context`
   * and persists it ONLY in `sessionStorage` for the current tab & origin.
   */
  async signInWithToken(rawToken: string): Promise<boolean> {
    const token = rawToken.trim();
    if (!token) {
      this.updateSnapshot({
        authError: "Enter an API access token.",
        authenticated: false,
        status: "auth_required",
      });
      return false;
    }

    const requestGeneration = ++this.generation;
    this.api.setAuthToken(token);
    this.updateSnapshot({
      authError: null,
      error: null,
      status: "loading",
    });

    try {
      const runtime = await this.api.platform.getRuntimeContext({
        priority: "high",
      });
      if (requestGeneration !== this.generation) {
        return false;
      }
      if (!this.isExplicitRemote) {
        this.writeStoredToken(token);
      }
      this.applyRuntimeContext(runtime);
      return true;
    } catch (error) {
      if (requestGeneration !== this.generation) {
        return false;
      }
      this.api.setAuthToken(null);
      if (!this.isExplicitRemote) {
        this.clearStoredToken();
      }
      const isAuthRejected =
        error instanceof ControlRoomApiError &&
        (error.status === 401 || error.status === 403);
      this.updateSnapshot({
        authError: isAuthRejected
          ? "Invalid or expired access token."
          : errorMessage(error, "Unable to verify access token."),
        authenticated: false,
        status: "auth_required",
      });
      return false;
    }
  }

  signOut(): void {
    this.generation += 1;
    this.api.setAuthToken(null);
    if (!this.isExplicitRemote) {
      this.clearStoredToken();
    }
    this.updateSnapshot({
      authError: null,
      authenticated: false,
      capabilities: DEFAULT_RUNTIME_CAPABILITIES,
      dataRoot: null,
      error: null,
      extraDataRoots: Object.freeze([]),
      hostname: null,
      status: this.snapshot.authRequired ? "auth_required" : "idle",
    });
  }

  private async fetchFullRuntimeContext(
    requestGeneration: number,
    signal?: AbortSignal,
  ): Promise<ResolvedRuntimeContext> {
    try {
      const runtime = await this.api.platform.getRuntimeContext({
        priority: "high",
        signal,
      });
      if (requestGeneration !== this.generation || signal?.aborted) {
        return this.snapshot;
      }
      this.applyRuntimeContext(runtime);
      return this.snapshot;
    } catch (error) {
      if (requestGeneration !== this.generation || isAbortError(error)) {
        return this.snapshot;
      }
      if (
        error instanceof ControlRoomApiError &&
        (error.status === 401 || error.status === 403)
      ) {
        this.handleAuthFailure(error);
        return this.snapshot;
      }
      this.updateSnapshot({
        error: errorMessage(error, "Failed to load runtime context."),
        status: "error",
      });
      return this.snapshot;
    }
  }

  private applyRuntimeContext(runtime: RuntimeContextResource): void {
    this.updateSnapshot({
      authError: null,
      authRequired: runtime.auth_required,
      authenticated: true,
      browseRootLocked: runtime.browse_root_locked,
      capabilities: Object.freeze({ ...runtime.capabilities }),
      dataRoot: runtime.data_root,
      error: null,
      extraDataRoots: Object.freeze([...runtime.extra_data_roots]),
      hostname: runtime.hostname,
      maxTextReadBytes: runtime.max_text_read_bytes,
      maxUploadBytes: runtime.max_upload_bytes,
      pathSeparator: normalizePathSeparator(runtime.path_separator),
      platformOs: runtime.platform_os,
      serverMode: runtime.server_mode,
      staticUiEnabled: runtime.static_ui_enabled,
      status: "ready",
    });
  }

  private handleAuthFailure(error: ControlRoomApiError): void {
    if (!this.isExplicitRemote) {
      const hadToken = Boolean(this.api.getAuthToken());
      this.api.setAuthToken(null);
      this.clearStoredToken();
      this.updateSnapshot({
        authError: hadToken
          ? "Your saved access token was rejected. Enter a valid token to continue."
          : null,
        authRequired: true,
        authenticated: false,
        error: null,
        status: "auth_required",
      });
      return;
    }

    this.updateSnapshot({
      authError: error.message || "Authentication failed for remote server.",
      authRequired: true,
      authenticated: false,
      error: error.message || "Authentication failed for remote server.",
      status: "error",
    });
  }

  private readStoredToken(): string | null {
    if (!this.storage || !this.originKey) return null;
    try {
      const raw = this.storage.getItem(this.originKey);
      const trimmed = raw?.trim();
      return trimmed ? trimmed : null;
    } catch {
      return null;
    }
  }

  private writeStoredToken(token: string): void {
    if (!this.storage || !this.originKey) return;
    try {
      this.storage.setItem(this.originKey, token);
    } catch {
      // Ignore storage quota or privacy-mode errors; token stays in memory.
    }
  }

  private clearStoredToken(): void {
    if (!this.storage || !this.originKey) return;
    try {
      this.storage.removeItem(this.originKey);
    } catch {
      // Ignore storage errors.
    }
  }

  private updateSnapshot(patch: Partial<ResolvedRuntimeContext>): void {
    this.snapshot = Object.freeze({
      ...this.snapshot,
      ...patch,
    });
    for (const listener of [...this.listeners]) {
      listener();
    }
  }
}

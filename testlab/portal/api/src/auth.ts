import { createHmac, randomBytes, timingSafeEqual } from "node:crypto";
import type { IncomingMessage, ServerResponse } from "node:http";

import {
  VALID_TOKEN_SCOPES as CONTRACT_VALID_TOKEN_SCOPES,
  type ApiTokenRecord,
  type ApiTokenScope,
  type AuthUserRecord,
  type RbacRole,
  type WorkerCredentialBinding,
} from "@testlab/contracts";
import {
  ForbiddenError,
  TestLabError,
  TestLabStore,
  ValidationError,
  type SecurityAuditContext,
} from "@testlab/orchestration";

import type { GitHubOAuthConfig, PortalAuthMode } from "./config.js";
import { extractClientIp, type TokenBucketRateLimiter } from "./rate-limit.js";
import { buildSecurityHeaders, isRequestHttps } from "./security.js";

export interface AuthenticatedPrincipal {
  readonly kind: "user" | "api_token" | "anonymous_dev";
  readonly actorLogin: string;
  readonly user: AuthUserRecord | null;
  readonly apiToken: ApiTokenRecord | null;
  readonly rbacRole: RbacRole;
  readonly isAdmin: boolean;
}

export interface AuthControllerOptions {
  readonly store: TestLabStore;
  readonly authMode: PortalAuthMode;
  readonly publicOrigin: string | null;
  readonly trustProxy: boolean;
  readonly githubOAuth: GitHubOAuthConfig | null;
  readonly githubIssuesToken?: string | null;
  readonly fetchImpl?: typeof fetch;
  readonly authStartRateLimiter?: TokenBucketRateLimiter;
}

const DEFAULT_HTTP_TOKEN_TTL_DAYS = 90;
const MAX_HTTP_TOKEN_TTL_DAYS = 365;
const DAY_MS = 86_400_000;
const CLOCK_SKEW_GRACE_MS = 60_000;

export function toSecurityAuditContext(
  principal: AuthenticatedPrincipal | null,
  req: IncomingMessage,
  trustProxy: boolean,
): SecurityAuditContext {
  const ipAddress = extractClientIp(req, trustProxy);
  if (!principal) {
    return { actor_kind: "system", actor_id: "anonymous", ip_address: ipAddress };
  }
  if (principal.kind === "user") {
    return {
      actor_kind: "user",
      actor_id: principal.user?.user_id ?? principal.actorLogin,
      ip_address: ipAddress,
    };
  }
  if (principal.kind === "api_token") {
    return {
      actor_kind: "api_token",
      actor_id: principal.apiToken?.token_id ?? principal.actorLogin,
      ip_address: ipAddress,
    };
  }
  return {
    actor_kind: "system",
    actor_id: principal.actorLogin,
    ip_address: ipAddress,
  };
}

function parseCookies(req: IncomingMessage): Record<string, string> {
  const raw = req.headers.cookie;
  const out: Record<string, string> = {};
  if (typeof raw !== "string" || !raw.trim()) return out;
  for (const part of raw.split(";")) {
    const idx = part.indexOf("=");
    if (idx <= 0) continue;
    const k = part.slice(0, idx).trim();
    const v = part.slice(idx + 1).trim();
    if (k) out[k] = v;
  }
  return out;
}

const VALID_TOKEN_SCOPES = new Set<ApiTokenScope>(CONTRACT_VALID_TOKEN_SCOPES);

function signState(rawNonce: string, secret: string, ttlSeconds = 600): string {
  const exp = Math.floor(Date.now() / 1000) + ttlSeconds;
  const payload = `${rawNonce}.${exp}`;
  const sig = createHmac("sha256", secret).update(payload, "utf8").digest("base64url");
  return `${payload}.${sig}`;
}

function verifySignedState(signed: string, secret: string): string | null {
  const parts = signed.split(".");
  if (parts.length !== 3 || !parts[0] || !parts[1] || !parts[2]) return null;
  const [nonce, expRaw, sig] = parts;
  const exp = Number(expRaw);
  if (!Number.isFinite(exp) || Date.now() > exp * 1000) return null;
  const payload = `${nonce}.${expRaw}`;
  const expectedSig = createHmac("sha256", secret).update(payload, "utf8").digest("base64url");
  const a = Buffer.from(sig, "utf8");
  const b = Buffer.from(expectedSig, "utf8");
  if (a.length !== b.length) return null;
  return timingSafeEqual(a, b) ? nonce : null;
}

function sessionCookieName(isHttps: boolean): string {
  return isHttps ? "__Host-fmv_session" : "fmv_session";
}

function stateCookieName(isHttps: boolean): string {
  return isHttps ? "__Host-fmv_oauth_state" : "fmv_oauth_state";
}

function formatCookie(
  name: string,
  value: string,
  options: { readonly isHttps: boolean; readonly maxAgeSeconds: number },
): string {
  const parts = [`${name}=${value}`, "Path=/", "HttpOnly", "SameSite=Lax", `Max-Age=${options.maxAgeSeconds}`];
  if (options.isHttps) {
    parts.push("Secure");
  }
  return parts.join("; ");
}

export class AuthController {
  private readonly store: TestLabStore;
  private readonly authMode: PortalAuthMode;
  private readonly publicOrigin: string | null;
  private readonly trustProxy: boolean;
  private readonly githubOAuth: GitHubOAuthConfig | null;
  private readonly githubIssuesToken: string | null;
  private readonly fetchImpl: typeof fetch;
  private readonly authStartRateLimiter: TokenBucketRateLimiter | null;

  constructor(options: AuthControllerOptions) {
    this.store = options.store;
    this.authMode = options.authMode;
    this.publicOrigin = options.publicOrigin;
    this.trustProxy = options.trustProxy;
    this.githubOAuth = options.githubOAuth;
    this.githubIssuesToken = options.githubIssuesToken ?? null;
    this.fetchImpl = options.fetchImpl ?? fetch;
    this.authStartRateLimiter = options.authStartRateLimiter ?? null;
  }

  get mode(): PortalAuthMode {
    return this.authMode;
  }

  resolveOptionalPrincipal(req: IncomingMessage): AuthenticatedPrincipal | null {
    const authHeader = req.headers.authorization;
    if (typeof authHeader === "string" && authHeader.startsWith("Bearer ")) {
      const raw = authHeader.slice("Bearer ".length).trim();
      const token = this.store.resolveApiToken(raw);
      if (token) {
        const ownerUser = this.store.getUser(token.owner_user_id);
        const ownerIsViewer = ownerUser?.rbac_role === "viewer";
        return {
          kind: "api_token",
          actorLogin: token.owner_github_login ?? `token:${token.token_prefix}`,
          user: null,
          apiToken: token,
          rbacRole: token.scopes.includes("operator") && !ownerIsViewer ? "member" : "viewer",
          // API tokens never inherit admin privilege for token/user administration.
          isAdmin: false,
        };
      }
    }

    const isHttps = isRequestHttps(req, this.trustProxy, this.publicOrigin);
    const cookies = parseCookies(req);
    // Strict __Host- prefix enforcement under HTTPS — never fall back to unprefixed cookies.
    const rawSession = cookies[sessionCookieName(isHttps)];
    if (rawSession) {
      const resolved = this.store.resolveUserSession(rawSession);
      if (resolved) {
        const isAdmin = resolved.user.rbac_role === "admin" || resolved.user.role === "admin";
        return {
          kind: "user",
          actorLogin: resolved.user.github_login,
          user: resolved.user,
          apiToken: null,
          rbacRole: isAdmin ? "admin" : resolved.user.rbac_role,
          isAdmin,
        };
      }
    }

    if (this.authMode === "disabled") {
      return {
        kind: "anonymous_dev",
        actorLogin: "operator",
        user: null,
        apiToken: null,
        rbacRole: "admin",
        isAdmin: true,
      };
    }

    return null;
  }

  /**
   * Tier 1 RBAC guard (viewer+): allows any signed-in user (viewer, member, scientific_reviewer, admin),
   * anonymous_dev in disabled mode, and API tokens with operator, reporter, or ui:recorder scope.
   */
  requireViewerPrincipal(req: IncomingMessage): AuthenticatedPrincipal {
    const principal = this.resolveOptionalPrincipal(req);
    if (!principal) {
      throw new TestLabError(
        401,
        "AUTH_REQUIRED",
        "Wymagane zalogowanie przez GitHub (lub ważny token API FullMagValid).",
      );
    }
    if (
      principal.kind === "api_token" &&
      principal.apiToken &&
      !principal.apiToken.scopes.includes("operator") &&
      !principal.apiToken.scopes.includes("reporter") &&
      !principal.apiToken.scopes.includes("ui:recorder")
    ) {
      throw new ForbiddenError("Ten token API nie posiada uprawnień odczytu/operatora.");
    }
    return principal;
  }

  /**
   * Tier 2 RBAC guard (member+): blocks read-only viewer users and reporter-only API tokens.
   * Allows member, scientific_reviewer, admin, anonymous_dev, and operator API tokens.
   */
  requireMemberPrincipal(req: IncomingMessage): AuthenticatedPrincipal {
    const principal = this.requireViewerPrincipal(req);
    if (principal.rbacRole === "viewer") {
      throw new ForbiddenError(
        "Rola 'viewer' posiada wyłącznie uprawnienia tylko do odczytu (wymagana co najmniej rola 'member').",
      );
    }
    if (
      principal.kind === "api_token" &&
      principal.apiToken &&
      !principal.apiToken.scopes.includes("operator")
    ) {
      throw new ForbiddenError("Ten token API (scope reporter) nie może wykonywać operacji modyfikujących.");
    }
    return principal;
  }

  /**
   * Tier 3 RBAC guard (scientific_reviewer+): requires interactive user session with
   * scientific_reviewer or admin role (or anonymous_dev in disabled mode).
   */
  requireReviewerPrincipal(req: IncomingMessage): AuthenticatedPrincipal {
    const principal = this.requireViewerPrincipal(req);
    if (principal.kind === "api_token") {
      throw new ForbiddenError(
        "Operacje recenzenta naukowego wymagają aktywnej sesji użytkownika ('scientific_reviewer' lub 'admin').",
      );
    }
    if (
      principal.kind === "user" &&
      principal.rbacRole !== "scientific_reviewer" &&
      principal.rbacRole !== "admin"
    ) {
      throw new ForbiddenError(
        "Operacja wymaga uprawnień recenzenta naukowego ('scientific_reviewer') lub administratora ('admin').",
      );
    }
    return principal;
  }

  /**
   * Tier 4 RBAC guard (admin browser session): strictly interactive admin session (or anonymous_dev in disabled mode);
   * never accessible via machine API tokens.
   */
  requireAdminSession(req: IncomingMessage): AuthenticatedPrincipal {
    const principal = this.requireViewerPrincipal(req);
    if (principal.kind === "api_token") {
      throw new ForbiddenError(
        "Operacje administracyjne wymagają aktywnej sesji przeglądarkowej administratora.",
      );
    }
    if (!principal.isAdmin || principal.rbacRole !== "admin") {
      throw new ForbiddenError("Operacja wymaga uprawnień administratora Hubu ('admin').");
    }
    return principal;
  }

  /**
   * Allows signed-in users, operator tokens, and reporter tokens (for read/query/cache routes).
   */
  requireAuthenticatedPrincipal(req: IncomingMessage): AuthenticatedPrincipal {
    return this.requireViewerPrincipal(req);
  }

  /**
   * Allows member+ users and operator tokens, rejecting viewer users and reporter-only tokens.
   */
  requireOperatorPrincipal(req: IncomingMessage): AuthenticatedPrincipal {
    return this.requireMemberPrincipal(req);
  }

  /**
   * Restricts token administration strictly to interactive browser user sessions (never API tokens).
   */
  requireTokenManagementPrincipal(req: IncomingMessage): AuthenticatedPrincipal {
    const principal = this.requireViewerPrincipal(req);
    if (principal.kind === "api_token") {
      throw new ForbiddenError("Zarządzanie tokenami API wymaga aktywnej sesji użytkownika w przeglądarce.");
    }
    return principal;
  }

  resolveDbWorkerCredential(rawBearerToken: string): WorkerCredentialBinding | null {
    const token = this.store.resolveApiToken(rawBearerToken);
    if (!token || !token.worker_id || !token.worker_type) {
      return null;
    }
    const requiredScope: ApiTokenScope = token.worker_type === "runner-ui" ? "worker:ui" : "worker:solver";
    if (!token.scopes.includes(requiredScope)) {
      return null;
    }
    return {
      token: rawBearerToken,
      worker_id: token.worker_id,
      worker_type: token.worker_type,
      allowed_environment_ids: token.allowed_environment_ids,
    };
  }

  requireCiIngestPrincipal(req: IncomingMessage): AuthenticatedPrincipal {
    const principal = this.resolveOptionalPrincipal(req);
    if (!principal) {
      throw new TestLabError(
        401,
        "AUTH_REQUIRED",
        "Wymagane poświadczenie CI (Bearer token z zakresem 'ci:ingest' lub sesja operatora).",
      );
    }
    if (principal.kind === "user" && principal.rbacRole === "viewer") {
      throw new ForbiddenError("Rola 'viewer' nie posiada uprawnień do zapisu raportów CI.");
    }
    if (
      principal.kind === "api_token" &&
      principal.apiToken &&
      !principal.apiToken.scopes.includes("ci:ingest") &&
      !principal.apiToken.scopes.includes("operator")
    ) {
      throw new ForbiddenError("Ten token API nie posiada uprawnień 'ci:ingest' ani 'operator'.");
    }
    return principal;
  }

  hasProvisionerApiToken(rawBearerToken: string): boolean {
    const token = this.store.resolveApiToken(rawBearerToken);
    return Boolean(token && token.scopes.includes("provisioner"));
  }

  private resolveOrigin(req: IncomingMessage): string {
    if (this.publicOrigin) return this.publicOrigin;
    const isHttps = isRequestHttps(req, this.trustProxy, this.publicOrigin);
    const host = typeof req.headers.host === "string" && req.headers.host.trim() ? req.headers.host.trim() : "127.0.0.1:4180";
    return `${isHttps ? "https" : "http"}://${host}`;
  }

  async handleAuthRoute(
    req: IncomingMessage,
    res: ServerResponse,
    method: string,
    pathname: string,
    url: URL,
    readJson: <T>() => Promise<T>,
    sendJson: (status: number, body: unknown, extraHeaders?: Record<string, string | string[]>) => void,
  ): Promise<boolean> {
    if (!pathname.startsWith("/api/auth/")) {
      return false;
    }

    const isHttps = isRequestHttps(req, this.trustProxy, this.publicOrigin);

    if (method === "GET" && pathname === "/api/auth/status") {
      const principal = this.resolveOptionalPrincipal(req);
      sendJson(200, {
        auth_mode: this.authMode,
        authenticated: Boolean(principal),
        user: principal?.user ?? null,
        actor: principal?.actorLogin ?? null,
        rbac_role: principal?.rbacRole ?? null,
        is_admin: principal?.isAdmin ?? false,
        github_repo: this.githubOAuth?.repo ?? null,
        public_origin: this.publicOrigin,
      });
      return true;
    }

    if (method === "GET" && pathname === "/api/auth/me") {
      const principal = this.requireViewerPrincipal(req);
      sendJson(200, {
        auth_mode: this.authMode,
        authenticated: true,
        user: principal.user,
        actor: principal.actorLogin,
        rbac_role: principal.rbacRole,
        is_admin: principal.isAdmin,
      });
      return true;
    }

    if (method === "GET" && pathname === "/api/auth/github/start") {
      if (this.authMode !== "github_oauth" || !this.githubOAuth) {
        sendJson(400, {
          error: "Logowanie GitHub OAuth jest wyłączone (FULLMAGVALID_AUTH_MODE=disabled).",
          code: "OAUTH_DISABLED",
        });
        return true;
      }
      if (this.authStartRateLimiter) {
        const decision = this.authStartRateLimiter.consume(
          `ip:${extractClientIp(req, this.trustProxy)}`,
        );
        if (!decision.allowed) {
          sendJson(
            429,
            {
              error: "Zbyt wiele prób rozpoczęcia logowania GitHub OAuth. Spróbuj ponownie za chwilę.",
              code: "RATE_LIMITED",
              retry_after_s: decision.retryAfterSeconds,
            },
            { "Retry-After": String(decision.retryAfterSeconds) },
          );
          return true;
        }
      }
      const nonce = randomBytes(24).toString("base64url");
      const signed = signState(nonce, this.githubOAuth.sessionSecret);
      const callbackUrl = `${this.resolveOrigin(req)}/api/auth/github/callback`;
      const ghUrl = new URL("https://github.com/login/oauth/authorize");
      ghUrl.searchParams.set("client_id", this.githubOAuth.clientId);
      ghUrl.searchParams.set("redirect_uri", callbackUrl);
      ghUrl.searchParams.set("state", nonce);
      ghUrl.searchParams.set("scope", "read:user");

      res.writeHead(302, {
        ...buildSecurityHeaders({ isHttps }),
        Location: ghUrl.toString(),
        "Cache-Control": "no-store",
        "Set-Cookie": formatCookie(stateCookieName(isHttps), signed, {
          isHttps,
          maxAgeSeconds: 600,
        }),
      });
      res.end();
      return true;
    }

    if (method === "GET" && pathname === "/api/auth/github/callback") {
      if (this.authMode !== "github_oauth" || !this.githubOAuth) {
        sendJson(400, { error: "Logowanie GitHub OAuth jest wyłączone.", code: "OAUTH_DISABLED" });
        return true;
      }
      const code = url.searchParams.get("code")?.trim() ?? "";
      const stateParam = url.searchParams.get("state")?.trim() ?? "";
      const cookies = parseCookies(req);
      // Strict cookie name matching — never fall back to unprefixed cookie under HTTPS.
      const stateCookie = cookies[stateCookieName(isHttps)] ?? "";
      const verifiedNonce = verifySignedState(stateCookie, this.githubOAuth.sessionSecret);

      if (!code || !stateParam || !verifiedNonce || verifiedNonce !== stateParam) {
        throw new TestLabError(400, "OAUTH_STATE_INVALID", "Nieprawidłowy lub wygasły parametr state logowania GitHub.");
      }

      const callbackUrl = `${this.resolveOrigin(req)}/api/auth/github/callback`;
      const tokenRes = await this.fetchImpl("https://github.com/login/oauth/access_token", {
        method: "POST",
        headers: {
          Accept: "application/json",
          "Content-Type": "application/json",
          "User-Agent": "FullMagValid-Hub",
        },
        body: JSON.stringify({
          client_id: this.githubOAuth.clientId,
          client_secret: this.githubOAuth.clientSecret,
          code,
          redirect_uri: callbackUrl,
        }),
      });
      if (!tokenRes.ok) {
        throw new TestLabError(502, "GITHUB_OAUTH_EXCHANGE_FAILED", "Nie udało się wymienić kodu OAuth w GitHub.");
      }
      const tokenData = (await tokenRes.json()) as { access_token?: string; error?: string };
      if (!tokenData.access_token) {
        throw new TestLabError(401, "GITHUB_OAUTH_REJECTED", `GitHub odrzucił logowanie (${tokenData.error ?? "no_token"}).`);
      }

      const userRes = await this.fetchImpl("https://api.github.com/user", {
        headers: {
          Authorization: `Bearer ${tokenData.access_token}`,
          Accept: "application/vnd.github+json",
          "User-Agent": "FullMagValid-Hub",
        },
      });
      if (!userRes.ok) {
        throw new TestLabError(502, "GITHUB_USER_FETCH_FAILED", "Nie udało się pobrać profilu użytkownika z GitHub.");
      }
      const ghUser = (await userRes.json()) as {
        id: number;
        login: string;
        name?: string | null;
        avatar_url?: string | null;
      };
      const loginLower = String(ghUser.login ?? "").trim().toLowerCase();
      if (!loginLower || !ghUser.id) {
        throw new TestLabError(502, "GITHUB_USER_INVALID", "Niepełny profil użytkownika z GitHub.");
      }

      const repoOwner = (this.githubOAuth.repo.split("/")[0] ?? "").toLowerCase();
      const normalizedAllowedUsers = this.githubOAuth.allowedUsers.map((u) => u.trim().toLowerCase());
      const normalizedAdminUsers = (this.githubOAuth.adminUsers ?? [])
        .map((u) => u.trim().toLowerCase())
        .filter(Boolean);
      const inAdminList = normalizedAdminUsers.includes(loginLower);
      const inAllowList = normalizedAllowedUsers.includes(loginLower) || inAdminList;
      let isCollaborator = inAllowList || loginLower === repoOwner;

      if (!isCollaborator) {
        const checkToken = this.githubIssuesToken || tokenData.access_token;
        const collabRes = await this.fetchImpl(
          `https://api.github.com/repos/${this.githubOAuth.repo}/collaborators/${encodeURIComponent(ghUser.login)}`,
          {
            headers: {
              Authorization: `Bearer ${checkToken}`,
              Accept: "application/vnd.github+json",
              "User-Agent": "FullMagValid-Hub",
            },
          },
        );
        if (collabRes.status === 204) {
          isCollaborator = true;
        } else if (collabRes.status === 401 || collabRes.status === 403) {
          console.error(
            JSON.stringify({
              event: "fullmagvalid.oauth.collaborator_check_insufficient_scope",
              repo: this.githubOAuth.repo,
              login: ghUser.login,
              status: collabRes.status,
              hint: "Add collaborator login to FULLMAGVALID_GITHUB_ALLOWED_USERS or grant repository collaborator read permission.",
            }),
          );
        }
      }

      if (!isCollaborator) {
        throw new ForbiddenError(
          `Konto GitHub '${ghUser.login}' nie jest współpracownikiem repozytorium '${this.githubOAuth.repo}'.`,
        );
      }

      const isBootstrapAdmin = inAdminList || loginLower === repoOwner;
      const user = this.store.upsertGitHubUser({
        github_id: ghUser.id,
        github_login: ghUser.login,
        display_name: ghUser.name ?? null,
        avatar_url: ghUser.avatar_url ?? null,
        is_bootstrap_admin: isBootstrapAdmin,
      });
      const { rawToken } = this.store.createUserSession(user.user_id, this.githubOAuth.sessionTtlSeconds);

      res.writeHead(302, {
        ...buildSecurityHeaders({ isHttps }),
        Location: "/",
        "Cache-Control": "no-store",
        "Set-Cookie": [
          formatCookie(sessionCookieName(isHttps), rawToken, {
            isHttps,
            maxAgeSeconds: this.githubOAuth.sessionTtlSeconds,
          }),
          formatCookie(stateCookieName(isHttps), "", { isHttps, maxAgeSeconds: 0 }),
        ],
      });
      res.end();
      return true;
    }

    if (method === "POST" && pathname === "/api/auth/logout") {
      const cookies = parseCookies(req);
      const rawSession = cookies[sessionCookieName(isHttps)];
      if (rawSession) {
        this.store.revokeUserSession(rawSession);
      }
      sendJson(
        200,
        { ok: true },
        {
          "Clear-Site-Data": '"cookies", "storage", "cache"',
          "Set-Cookie": [
            formatCookie(sessionCookieName(isHttps), "", { isHttps, maxAgeSeconds: 0 }),
            formatCookie(stateCookieName(isHttps), "", { isHttps, maxAgeSeconds: 0 }),
          ],
        },
      );
      return true;
    }

    if (method === "GET" && pathname === "/api/auth/tokens") {
      const principal = this.requireTokenManagementPrincipal(req);
      const tokens = principal.isAdmin
        ? this.store.listApiTokens()
        : principal.user
          ? this.store.listApiTokens(principal.user.user_id)
          : [];
      sendJson(200, { tokens });
      return true;
    }

    if (method === "POST" && pathname === "/api/auth/tokens") {
      const principal = this.requireTokenManagementPrincipal(req);
      if (principal.kind === "user" && principal.rbacRole === "viewer") {
        throw new ForbiddenError("Rola 'viewer' nie posiada uprawnień do generowania tokenów API.");
      }
      let ownerUserId = principal.user?.user_id ?? null;
      if (!ownerUserId && principal.kind === "anonymous_dev") {
        const localAdmin = this.store.upsertGitHubUser({
          github_id: -1,
          github_login: "local-operator",
          display_name: "Local Operator",
          role: "admin",
        });
        ownerUserId = localAdmin.user_id;
      }
      if (!ownerUserId) {
        throw new ForbiddenError("Tworzenie nowych tokenów wymaga aktywnej sesji użytkownika.");
      }

      const body = await readJson<{
        label?: unknown;
        scopes?: unknown;
        worker_id?: unknown;
        worker_type?: unknown;
        allowed_environment_ids?: unknown;
        expires_at?: unknown;
        expires_in_days?: unknown;
      }>();
      if (typeof body.label !== "string" || !body.label.trim() || !Array.isArray(body.scopes) || body.scopes.length === 0) {
        throw new ValidationError("Wymagane pola: label (tekst) oraz niepusta tablica scopes.");
      }
      const scopes: ApiTokenScope[] = [];
      for (const sc of body.scopes) {
        if (typeof sc !== "string" || !VALID_TOKEN_SCOPES.has(sc as ApiTokenScope)) {
          throw new ValidationError(`Nieznany zakres tokenu API: '${String(sc)}'.`);
        }
        scopes.push(sc as ApiTokenScope);
      }
      const hasPrivilegedScope = scopes.some(
        (sc) =>
          sc === "operator" ||
          sc === "provisioner" ||
          sc === "worker:solver" ||
          sc === "worker:ui" ||
          sc === "ci:ingest",
      );
      if (hasPrivilegedScope && !principal.isAdmin) {
        throw new ForbiddenError(
          "Tylko administrator Hubu może generować tokeny o zakresach operator, provisioner lub worker:*.",
        );
      }

      const nowMs = Date.now();
      let resolvedExpiresAt: string;
      if (body.expires_at === null || body.expires_in_days === null) {
        throw new ValidationError(
          `Tokeny API generowane przez HTTP muszą posiadać termin wygaśnięcia (maksymalnie ${MAX_HTTP_TOKEN_TTL_DAYS} dni).`,
        );
      }
      if (body.expires_in_days !== undefined) {
        if (
          typeof body.expires_in_days !== "number" ||
          !Number.isFinite(body.expires_in_days) ||
          body.expires_in_days <= 0 ||
          body.expires_in_days > MAX_HTTP_TOKEN_TTL_DAYS
        ) {
          throw new ValidationError(
            `Pole expires_in_days musi być liczbą z przedziału 1..${MAX_HTTP_TOKEN_TTL_DAYS} dni.`,
          );
        }
        resolvedExpiresAt = new Date(nowMs + body.expires_in_days * DAY_MS).toISOString();
      } else if (body.expires_at !== undefined) {
        if (typeof body.expires_at !== "string" || !body.expires_at.trim()) {
          throw new ValidationError("Pole expires_at musi być prawidłowym znacznikiem czasu ISO-8601.");
        }
        const parsedExpMs = Date.parse(body.expires_at.trim());
        if (
          Number.isNaN(parsedExpMs) ||
          parsedExpMs <= nowMs ||
          parsedExpMs - nowMs > MAX_HTTP_TOKEN_TTL_DAYS * DAY_MS + CLOCK_SKEW_GRACE_MS
        ) {
          throw new ValidationError(
            `Data wygaśnięcia tokenu (expires_at) musi znajdować się w przyszłości i nie przekraczać ${MAX_HTTP_TOKEN_TTL_DAYS} dni.`,
          );
        }
        resolvedExpiresAt = new Date(parsedExpMs).toISOString();
      } else {
        resolvedExpiresAt = new Date(nowMs + DEFAULT_HTTP_TOKEN_TTL_DAYS * DAY_MS).toISOString();
      }

      const workerId =
        typeof body.worker_id === "string" && body.worker_id.trim() ? body.worker_id.trim() : null;
      const workerType =
        body.worker_type === null || body.worker_type === undefined || body.worker_type === ""
          ? null
          : body.worker_type === "runner-solver" || body.worker_type === "runner-ui"
            ? body.worker_type
            : (() => {
                throw new ValidationError("worker_type musi być równy 'runner-solver' lub 'runner-ui'.");
              })();
      if ((scopes.includes("worker:solver") || scopes.includes("worker:ui")) && (!workerId || !workerType)) {
        throw new ValidationError("Token workera wymaga podania worker_id oraz zgodnego worker_type.");
      }
      const allowedEnvironmentIds = Array.isArray(body.allowed_environment_ids)
        ? body.allowed_environment_ids.filter((e): e is string => typeof e === "string" && e.trim().length > 0)
        : [];

      const { rawToken, token } = this.store.createApiToken(
        {
          owner_user_id: ownerUserId,
          label: body.label.trim(),
          scopes,
          worker_id: workerId,
          worker_type: workerType,
          allowed_environment_ids: allowedEnvironmentIds,
          expires_at: resolvedExpiresAt,
        },
        toSecurityAuditContext(principal, req, this.trustProxy),
      );
      sendJson(201, { token_plaintext: rawToken, token });
      return true;
    }

    const tokenDeleteMatch = pathname.match(/^\/api\/auth\/tokens\/([^/]+)$/);
    if (method === "DELETE" && tokenDeleteMatch) {
      const principal = this.requireTokenManagementPrincipal(req);
      const actorId = principal.user?.user_id ?? "local-operator";
      const ok = this.store.revokeApiToken(
        tokenDeleteMatch[1]!,
        actorId,
        principal.isAdmin,
        toSecurityAuditContext(principal, req, this.trustProxy),
      );
      if (!ok) {
        sendJson(404, { error: "Nie znaleziono aktywnego tokenu lub brak uprawnień.", code: "NOT_FOUND" });
        return true;
      }
      sendJson(200, { revoked: true, token_id: tokenDeleteMatch[1]! });
      return true;
    }

    return false;
  }
}

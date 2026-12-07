import { createHmac, randomBytes, timingSafeEqual } from "node:crypto";
import type { IncomingMessage, ServerResponse } from "node:http";

import type { ApiTokenRecord, ApiTokenScope, AuthUserRecord, WorkerCredentialBinding } from "@testlab/contracts";
import { ForbiddenError, TestLabError, TestLabStore, ValidationError } from "@testlab/orchestration";

import type { GitHubOAuthConfig, PortalAuthMode } from "./config.js";
import { buildSecurityHeaders, isRequestHttps } from "./security.js";

export interface AuthenticatedPrincipal {
  readonly kind: "user" | "api_token" | "anonymous_dev";
  readonly actorLogin: string;
  readonly user: AuthUserRecord | null;
  readonly apiToken: ApiTokenRecord | null;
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

function signState(rawNonce: string, secret: string): string {
  const sig = createHmac("sha256", secret).update(rawNonce, "utf8").digest("base64url");
  return `${rawNonce}.${sig}`;
}

function verifySignedState(signed: string, secret: string): string | null {
  const parts = signed.split(".");
  if (parts.length !== 2 || !parts[0] || !parts[1]) return null;
  const expected = signState(parts[0], secret);
  const a = Buffer.from(signed, "utf8");
  const b = Buffer.from(expected, "utf8");
  if (a.length !== b.length) return null;
  return timingSafeEqual(a, b) ? parts[0] : null;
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

  constructor(options: AuthControllerOptions) {
    this.store = options.store;
    this.authMode = options.authMode;
    this.publicOrigin = options.publicOrigin;
    this.trustProxy = options.trustProxy;
    this.githubOAuth = options.githubOAuth;
    this.githubIssuesToken = options.githubIssuesToken ?? null;
    this.fetchImpl = options.fetchImpl ?? fetch;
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
        return {
          kind: "api_token",
          actorLogin: token.owner_github_login ?? `token:${token.token_prefix}`,
          user: null,
          apiToken: token,
          isAdmin: token.scopes.includes("operator"),
        };
      }
    }

    const cookies = parseCookies(req);
    const rawSession = cookies["__Host-fmv_session"] ?? cookies["fmv_session"];
    if (rawSession) {
      const resolved = this.store.resolveUserSession(rawSession);
      if (resolved) {
        return {
          kind: "user",
          actorLogin: resolved.user.github_login,
          user: resolved.user,
          apiToken: null,
          isAdmin: resolved.user.role === "admin",
        };
      }
    }

    if (this.authMode === "disabled") {
      return {
        kind: "anonymous_dev",
        actorLogin: "operator",
        user: null,
        apiToken: null,
        isAdmin: true,
      };
    }

    return null;
  }

  requireOperatorPrincipal(req: IncomingMessage): AuthenticatedPrincipal {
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
      !principal.apiToken.scopes.includes("reporter")
    ) {
      throw new ForbiddenError("Ten token API nie posiada uprawnień operatora ani reportera.");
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
        public_origin: this.publicOrigin,
      });
      return true;
    }

    if (method === "GET" && pathname === "/api/auth/me") {
      const principal = this.requireOperatorPrincipal(req);
      sendJson(200, {
        auth_mode: this.authMode,
        authenticated: true,
        user: principal.user,
        actor: principal.actorLogin,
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
      const stateCookie = cookies[stateCookieName(isHttps)] ?? cookies["fmv_oauth_state"] ?? "";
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
      const inAllowList = this.githubOAuth.allowedUsers.includes(loginLower);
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
        isCollaborator = collabRes.status === 204;
      }

      if (!isCollaborator) {
        throw new ForbiddenError(
          `Konto GitHub '${ghUser.login}' nie jest współpracownikiem repozytorium '${this.githubOAuth.repo}'.`,
        );
      }

      const user = this.store.upsertGitHubUser({
        github_id: ghUser.id,
        github_login: ghUser.login,
        display_name: ghUser.name ?? null,
        avatar_url: ghUser.avatar_url ?? null,
        role: loginLower === repoOwner ? "admin" : "member",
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
      const rawSession = cookies["__Host-fmv_session"] ?? cookies["fmv_session"];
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
      const principal = this.requireOperatorPrincipal(req);
      const tokens = principal.isAdmin
        ? this.store.listApiTokens()
        : principal.user
          ? this.store.listApiTokens(principal.user.user_id)
          : [];
      sendJson(200, { tokens });
      return true;
    }

    if (method === "POST" && pathname === "/api/auth/tokens") {
      const principal = this.requireOperatorPrincipal(req);
      let ownerUserId = principal.user?.user_id ?? null;
      if (!ownerUserId && principal.kind === "anonymous_dev") {
        const localAdmin = this.store.upsertGitHubUser({
          github_id: 1,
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
        label?: string;
        scopes?: ApiTokenScope[];
        worker_id?: string | null;
        worker_type?: "runner-solver" | "runner-ui" | null;
        allowed_environment_ids?: string[];
      }>();
      if (!body.label || !Array.isArray(body.scopes) || body.scopes.length === 0) {
        throw new ValidationError("Wymagane pola: label oraz niepusta tablica scopes.");
      }

      const { rawToken, token } = this.store.createApiToken({
        owner_user_id: ownerUserId,
        label: body.label,
        scopes: body.scopes,
        worker_id: body.worker_id ?? null,
        worker_type: body.worker_type ?? null,
        allowed_environment_ids: body.allowed_environment_ids ?? [],
      });
      sendJson(201, { token_plaintext: rawToken, token });
      return true;
    }

    const tokenDeleteMatch = pathname.match(/^\/api\/auth\/tokens\/([^/]+)$/);
    if (method === "DELETE" && tokenDeleteMatch) {
      const principal = this.requireOperatorPrincipal(req);
      const actorId = principal.user?.user_id ?? "local-operator";
      const ok = this.store.revokeApiToken(tokenDeleteMatch[1]!, actorId, principal.isAdmin);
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

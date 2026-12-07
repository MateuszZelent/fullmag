import type { IncomingMessage, ServerResponse } from "node:http";

export interface SecurityHeaderOptions {
  readonly isHttps: boolean;
  readonly isHtml?: boolean;
}

export function isRequestHttps(req: IncomingMessage, trustProxy: boolean, publicOrigin: string | null): boolean {
  if (publicOrigin?.startsWith("https://")) {
    if (trustProxy) {
      const forwardedProto = req.headers["x-forwarded-proto"];
      if (typeof forwardedProto === "string") {
        const first = forwardedProto.split(",")[0]?.trim().toLowerCase();
        if (first === "https") return true;
        if (first === "http") return false;
      }
    }
    return true;
  }
  if (trustProxy) {
    const forwardedProto = req.headers["x-forwarded-proto"];
    if (typeof forwardedProto === "string" && forwardedProto.split(",")[0]?.trim().toLowerCase() === "https") {
      return true;
    }
  }
  return Boolean((req.socket as { encrypted?: boolean }).encrypted);
}

export function buildSecurityHeaders(options: SecurityHeaderOptions): Record<string, string> {
  const headers: Record<string, string> = {
    "X-Content-Type-Options": "nosniff",
    "X-Frame-Options": "DENY",
    "Referrer-Policy": "strict-origin-when-cross-origin",
    "Permissions-Policy": "camera=(), geolocation=(), microphone=()",
    "Cross-Origin-Opener-Policy": "same-origin-allow-popups",
    "Cross-Origin-Resource-Policy": "same-origin",
  };

  if (options.isHttps) {
    // Start with a short HSTS max-age per Modern Web Guidance §1.1 rollout safety.
    headers["Strict-Transport-Security"] = "max-age=300; includeSubDomains";
  }

  if (options.isHtml) {
    headers["Content-Security-Policy"] = [
      "default-src 'self'",
      "script-src 'self'",
      "style-src 'self' 'unsafe-inline'",
      "img-src 'self' data: https://avatars.githubusercontent.com",
      "font-src 'self' data:",
      "connect-src 'self'",
      "object-src 'none'",
      "base-uri 'none'",
      "frame-ancestors 'none'",
      "form-action 'self' https://github.com",
    ].join("; ");
  }

  return headers;
}

/**
 * Modern Web Guidance §3.7 Fetch Metadata resource isolation middleware.
 * Rejects suspicious cross-site API/resource requests BEFORE authentication
 * so responses never leak timing or session existence.
 */
export function isFetchMetadataAllowed(
  req: IncomingMessage,
  res: ServerResponse,
  method: string,
  pathname: string,
): boolean {
  res.setHeader("Vary", "Sec-Fetch-Dest, Sec-Fetch-Mode, Sec-Fetch-Site");

  const siteRaw = req.headers["sec-fetch-site"];
  const site = typeof siteRaw === "string" ? siteRaw.trim().toLowerCase() : "";
  if (!site) {
    // Non-browser clients (CLI, workers, legacy browsers) do not send Sec-Fetch-Site.
    return true;
  }

  if (site === "same-origin" || site === "none") {
    return true;
  }

  const modeRaw = req.headers["sec-fetch-mode"];
  const destRaw = req.headers["sec-fetch-dest"];
  const mode = typeof modeRaw === "string" ? modeRaw.trim().toLowerCase() : "";
  const dest = typeof destRaw === "string" ? destRaw.trim().toLowerCase() : "";

  // Allow standard top-level GET navigations (including GitHub OAuth redirects back to callback).
  if (
    site === "cross-site" &&
    method === "GET" &&
    mode === "navigate" &&
    dest !== "object" &&
    dest !== "embed"
  ) {
    return true;
  }

  // Explicitly allow GitHub OAuth callback GET even if a proxy/browser omits mode=navigate.
  if (method === "GET" && pathname === "/api/auth/github/callback") {
    return true;
  }

  return false;
}

/**
 * Modern Web Guidance §1.6 strict Origin validation for EventSource / streaming connections.
 */
export function isAllowedStreamOrigin(
  req: IncomingMessage,
  publicOrigin: string | null,
  trustProxy: boolean,
): boolean {
  const originHeader = req.headers.origin;
  if (typeof originHeader !== "string" || !originHeader.trim()) {
    // Same-origin GET EventSource requests may omit Origin; non-browser clients also omit it.
    return true;
  }

  const origin = originHeader.trim();
  const allowed = new Set<string>();
  if (publicOrigin) {
    allowed.add(publicOrigin);
  }
  const host = typeof req.headers.host === "string" ? req.headers.host.trim() : "";
  if (host) {
    const proto = isRequestHttps(req, trustProxy, publicOrigin) ? "https" : "http";
    allowed.add(`${proto}://${host}`);
    if (host.startsWith("127.0.0.1:") || host.startsWith("localhost:")) {
      allowed.add(`http://${host}`);
    }
  }
  return allowed.has(origin);
}

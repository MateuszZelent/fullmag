import http from "node:http";
import https from "node:https";
import type { Socket } from "node:net";
import type { Duplex } from "node:stream";

export interface ModeARecorderRouteContext {
  readonly req: http.IncomingMessage;
  readonly res: http.ServerResponse;
  readonly pathname: string;
  readonly searchParams: URLSearchParams;
}

export interface ModeALoopbackMultiplexerOptions {
  readonly targetOrigin: string;
  readonly apiTargetOrigin?: string;
  readonly recorderHtml: string | (() => string);
  readonly port?: number;
  readonly host?: string;
  readonly onRecorderApiRequest?: (
    ctx: ModeARecorderRouteContext,
  ) => Promise<boolean> | boolean;
  readonly onRecorderWebSocketUpgrade?: (
    req: http.IncomingMessage,
    socket: Duplex,
    head: Buffer,
  ) => void;
}

export interface ModeALoopbackMultiplexerHandle {
  readonly origin: string;
  readonly port: number;
  readonly targetOrigin: string;
  close(): Promise<void>;
}

const HOP_BY_HOP_RESPONSE_HEADERS = new Set([
  "connection",
  "keep-alive",
  "proxy-authenticate",
  "proxy-authorization",
  "te",
  "trailer",
  "transfer-encoding",
]);

function assertLoopbackBindHost(host: string): "127.0.0.1" {
  const trimmed = host.trim();
  if (trimmed !== "127.0.0.1") {
    throw new Error(
      `MODE_A_NON_LOOPBACK_FORBIDDEN: Mode A multiplexer must bind exclusively to 127.0.0.1 (received '${host}').`,
    );
  }
  return "127.0.0.1";
}

function parseOriginUrl(rawOrigin: string, label: string): URL {
  let parsed: URL;
  try {
    parsed = new URL(rawOrigin.trim());
  } catch {
    throw new Error(`INVALID_${label}_ORIGIN: '${rawOrigin}' is not a valid HTTP/HTTPS URL.`);
  }
  if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
    throw new Error(
      `INVALID_${label}_ORIGIN: unsupported protocol '${parsed.protocol}' in '${rawOrigin}'.`,
    );
  }
  return parsed;
}

function buildUpstreamForwardHeaders(
  incomingHeaders: http.IncomingHttpHeaders,
  upstreamUrl: URL,
  muxOrigin: string,
  extra?: Readonly<Record<string, string>>,
): Record<string, string | string[]> {
  const out: Record<string, string | string[]> = {};
  for (const [rawKey, rawVal] of Object.entries(incomingHeaders)) {
    if (rawVal === undefined) continue;
    const lower = rawKey.toLowerCase();
    if (HOP_BY_HOP_RESPONSE_HEADERS.has(lower) || lower === "upgrade") {
      continue;
    }
    if (lower === "host") {
      out.host = upstreamUrl.host;
      continue;
    }
    if (lower === "origin" && typeof rawVal === "string" && rawVal === muxOrigin) {
      out.origin = upstreamUrl.origin;
      continue;
    }
    if (lower === "referer" && typeof rawVal === "string" && rawVal.startsWith(muxOrigin)) {
      out.referer = `${upstreamUrl.origin}${rawVal.slice(muxOrigin.length)}`;
      continue;
    }
    out[rawKey] = rawVal;
  }
  out.host = upstreamUrl.host;
  if (extra) {
    for (const [k, v] of Object.entries(extra)) {
      out[k] = v;
    }
  }
  return out;
}

/**
 * Starts the Mode A Same-Origin Loopback Multiplexer (`127.0.0.1:<port>`):
 * - Serves `/__fmv_recorder__` (the `1760×900` Mode A shell: `1440×900` `<iframe src="/workspace">` + `320 px` `<StageRecorderRail>`)
 * - Dispatches `/__fmv_recorder__/*` recorder state/command endpoints locally
 * - Reverse-proxies all Control Room HTTP paths (`/`, `/workspace`, `/_next/*`, `/v2/*`, preserving `Content-Security-Policy: frame-ancestors 'self'` and response headers)
 * - Tunnels raw TCP / WebSocket `upgrade` connections (`/v2/sessions/current/events/ws`, HMR, etc.) to `targetOrigin`
 */
export async function startModeALoopbackMultiplexer(
  options: ModeALoopbackMultiplexerOptions,
): Promise<ModeALoopbackMultiplexerHandle> {
  const bindHost = assertLoopbackBindHost(options.host ?? "127.0.0.1");
  const requestedPort = options.port ?? 0;
  const targetUrl = parseOriginUrl(options.targetOrigin, "TARGET");
  const apiUrl = options.apiTargetOrigin
    ? parseOriginUrl(options.apiTargetOrigin, "API_TARGET")
    : targetUrl;

  const activeSockets = new Set<Socket | Duplex>();
  let muxOrigin = `http://${bindHost}:${requestedPort}`;

  function selectUpstreamForPathname(pathname: string): URL {
    if (pathname === "/v2" || pathname.startsWith("/v2/")) {
      return apiUrl;
    }
    return targetUrl;
  }

  function trackSocket(sock: Socket | Duplex): void {
    activeSockets.add(sock);
    sock.on("close", () => {
      activeSockets.delete(sock);
    });
  }

  const server = http.createServer(async (req, res) => {
    const rawUrl = req.url ?? "/";
    let parsedReqUrl: URL;
    try {
      parsedReqUrl = new URL(rawUrl, muxOrigin);
    } catch {
      res.writeHead(400, { "content-type": "application/json; charset=utf-8" });
      res.end(JSON.stringify({ error: "BAD_REQUEST_URL" }));
      return;
    }

    const { pathname, search, searchParams } = parsedReqUrl;

    // 1. Mode A Recorder Shell (`/__fmv_recorder__`)
    if (pathname === "/__fmv_recorder__" || pathname === "/__fmv_recorder__/") {
      const html =
        typeof options.recorderHtml === "function"
          ? options.recorderHtml()
          : options.recorderHtml;
      res.writeHead(200, {
        "content-type": "text/html; charset=utf-8",
        "cache-control": "no-store",
        "content-security-policy":
          "default-src 'self' 'unsafe-inline' data: blob:; frame-ancestors 'self'",
      });
      res.end(html);
      return;
    }

    // 2. Mode A Recorder API / state endpoints (`/__fmv_recorder__/*`)
    if (pathname.startsWith("/__fmv_recorder__/")) {
      try {
        if (options.onRecorderApiRequest) {
          const handled = await options.onRecorderApiRequest({
            req,
            res,
            pathname,
            searchParams,
          });
          if (handled || res.writableEnded || res.headersSent) {
            return;
          }
        }
        res.writeHead(404, { "content-type": "application/json; charset=utf-8" });
        res.end(JSON.stringify({ error: "RECORDER_ENDPOINT_NOT_FOUND", pathname }));
      } catch (err) {
        if (!res.headersSent) {
          res.writeHead(500, { "content-type": "application/json; charset=utf-8" });
        }
        if (!res.writableEnded) {
          res.end(
            JSON.stringify({
              error: "RECORDER_ENDPOINT_ERROR",
              message: err instanceof Error ? err.message : String(err),
            }),
          );
        }
      }
      return;
    }

    // 3. Reverse-proxy HTTP request to Control Room / fullmag-api upstream
    const upstream = selectUpstreamForPathname(pathname);
    const transport = upstream.protocol === "https:" ? https : http;
    const upstreamPort = upstream.port
      ? Number(upstream.port)
      : upstream.protocol === "https:"
        ? 443
        : 80;
    const basePath = upstream.pathname === "/" ? "" : upstream.pathname.replace(/\/+$/, "");
    const targetPath = `${basePath}${pathname}${search}`;

    const proxyReq = transport.request(
      {
        protocol: upstream.protocol,
        hostname: upstream.hostname,
        port: upstreamPort,
        method: req.method ?? "GET",
        path: targetPath,
        headers: buildUpstreamForwardHeaders(req.headers, upstream, muxOrigin),
      },
      (proxyRes) => {
        const responseHeaders: http.OutgoingHttpHeaders = {};
        for (const [k, v] of Object.entries(proxyRes.headers)) {
          if (v === undefined) continue;
          const lower = k.toLowerCase();
          if (HOP_BY_HOP_RESPONSE_HEADERS.has(lower)) continue;
          if (lower === "location" && typeof v === "string" && v.startsWith(upstream.origin)) {
            responseHeaders[k] = `${muxOrigin}${v.slice(upstream.origin.length)}`;
            continue;
          }
          responseHeaders[k] = v;
        }
        res.writeHead(proxyRes.statusCode ?? 502, responseHeaders);
        proxyRes.pipe(res);
      },
    );

    proxyReq.on("error", (err) => {
      if (!res.headersSent) {
        res.writeHead(502, { "content-type": "application/json; charset=utf-8" });
      }
      if (!res.writableEnded) {
        res.end(
          JSON.stringify({
            error: "MODE_A_UPSTREAM_UNREACHABLE",
            targetOrigin: upstream.origin,
            message: err.message,
          }),
        );
      }
    });

    req.on("aborted", () => {
      proxyReq.destroy();
    });

    req.pipe(proxyReq);
  });

  server.on("connection", (socket) => {
    trackSocket(socket);
  });

  // 4. Raw TCP / WebSocket `upgrade` tunneling
  server.on("upgrade", (req, clientSocket, head) => {
    trackSocket(clientSocket);
    clientSocket.on("error", () => {
      clientSocket.destroy();
    });

    let parsedReqUrl: URL;
    try {
      parsedReqUrl = new URL(req.url ?? "/", muxOrigin);
    } catch {
      clientSocket.destroy();
      return;
    }

    const { pathname, search } = parsedReqUrl;
    if (pathname === "/__fmv_recorder__" || pathname.startsWith("/__fmv_recorder__/")) {
      if (options.onRecorderWebSocketUpgrade) {
        options.onRecorderWebSocketUpgrade(req, clientSocket, head);
      } else {
        clientSocket.destroy();
      }
      return;
    }

    const upstream = selectUpstreamForPathname(pathname);
    const transport = upstream.protocol === "https:" ? https : http;
    const upstreamPort = upstream.port
      ? Number(upstream.port)
      : upstream.protocol === "https:"
        ? 443
        : 80;
    const basePath = upstream.pathname === "/" ? "" : upstream.pathname.replace(/\/+$/, "");
    const targetPath = `${basePath}${pathname}${search}`;
    const upgradeHeader =
      typeof req.headers.upgrade === "string" ? req.headers.upgrade : "websocket";

    const proxyReq = transport.request({
      protocol: upstream.protocol,
      hostname: upstream.hostname,
      port: upstreamPort,
      method: req.method ?? "GET",
      path: targetPath,
      headers: buildUpstreamForwardHeaders(req.headers, upstream, muxOrigin, {
        Connection: "Upgrade",
        Upgrade: upgradeHeader,
      }),
    });

    proxyReq.on("error", () => {
      if (!clientSocket.destroyed) {
        clientSocket.write("HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\n\r\n");
        clientSocket.destroy();
      }
    });

    proxyReq.on("response", (proxyRes) => {
      // Upstream rejected WebSocket upgrade with a standard HTTP response
      if (clientSocket.destroyed) {
        proxyRes.resume();
        return;
      }
      const statusLine = `HTTP/1.1 ${proxyRes.statusCode ?? 502} ${proxyRes.statusMessage ?? "Error"}\r\n`;
      const headerLines: string[] = [];
      for (let i = 0; i < proxyRes.rawHeaders.length; i += 2) {
        const hk = proxyRes.rawHeaders[i];
        const hv = proxyRes.rawHeaders[i + 1];
        if (hk && hv !== undefined) {
          headerLines.push(`${hk}: ${hv}\r\n`);
        }
      }
      clientSocket.write(`${statusLine}${headerLines.join("")}\r\n`);
      proxyRes.pipe(clientSocket);
    });

    proxyReq.on("upgrade", (proxyRes, proxySocket, proxyHead) => {
      trackSocket(proxySocket);
      proxySocket.on("error", () => {
        clientSocket.destroy();
      });
      clientSocket.on("close", () => {
        proxySocket.destroy();
      });
      proxySocket.on("close", () => {
        clientSocket.destroy();
      });

      const statusLine = `HTTP/1.1 ${proxyRes.statusCode ?? 101} ${proxyRes.statusMessage ?? "Switching Protocols"}\r\n`;
      const headerLines: string[] = [];
      for (let i = 0; i < proxyRes.rawHeaders.length; i += 2) {
        const hk = proxyRes.rawHeaders[i];
        const hv = proxyRes.rawHeaders[i + 1];
        if (hk && hv !== undefined) {
          headerLines.push(`${hk}: ${hv}\r\n`);
        }
      }
      clientSocket.write(`${statusLine}${headerLines.join("")}\r\n`);

      if (head && head.length > 0) {
        proxySocket.write(head);
      }
      if (proxyHead && proxyHead.length > 0) {
        clientSocket.write(proxyHead);
      }

      proxySocket.pipe(clientSocket);
      clientSocket.pipe(proxySocket);
    });

    proxyReq.end();
  });

  await new Promise<void>((resolve, reject) => {
    server.once("error", reject);
    server.listen(requestedPort, bindHost, () => {
      server.removeListener("error", reject);
      resolve();
    });
  });

  const addr = server.address();
  if (!addr || typeof addr === "string") {
    server.close();
    throw new Error("MODE_A_MULTIPLEXER_BIND_ERROR: failed to resolve bound TCP port.");
  }

  const boundPort = addr.port;
  muxOrigin = `http://${bindHost}:${boundPort}`;

  let closed = false;
  return {
    origin: muxOrigin,
    port: boundPort,
    targetOrigin: targetUrl.origin,
    async close(): Promise<void> {
      if (closed) return;
      closed = true;
      server.closeAllConnections?.();
      for (const sock of activeSockets) {
        sock.destroy();
      }
      activeSockets.clear();
      await new Promise<void>((resolve) => {
        server.close(() => resolve());
      });
    },
  };
}

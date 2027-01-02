// Keep same-origin API traffic independent of the Next development event loop.
import { spawn } from "node:child_process";
import { closeSync, constants as fsConstants, fstatSync, lstatSync, openSync, readSync } from "node:fs";
import { createServer } from "node:http";
import httpxy from "next/dist/compiled/httpxy/index.js";

const { ProxyServer } = httpxy;

// The synchronous Mesh command can wait for rendering, capture and acceptance.
const API_PROXY_TIMEOUT_MS = (30 + 90 + 1800) * 1000 + 250;
const MAX_GATEWAY_TOKEN_BYTES = 256;
const MCP_EXACT_PATH = "/v2/mcp";
const GATEWAY_ATTESTATION_HEADER = "x-fullmag-dev-gateway-attestation";

const NEXT_CHILD_STRIPPED_ENV_KEYS = [
  "FULLMAG_MCP_GATEWAY_TOKEN",
  "FULLMAG_MCP_GATEWAY_TOKEN_FILE",
  "FULLMAG_API_AUTH_TOKEN",
  "FULLMAG_API_AUTH_TOKEN_FILE",
];

function isApiRequest(url) {
  return url === "/v2" || url.startsWith("/v2/") || url.startsWith("/v2?");
}

function requestPathOnly(url) {
  return String(url ?? "").split("?", 1)[0];
}

function isExactMcpPath(url) {
  return requestPathOnly(url) === MCP_EXACT_PATH;
}

function isMcpOrSubpath(url) {
  const path = requestPathOnly(url);
  if (path === MCP_EXACT_PATH || path.startsWith(`${MCP_EXACT_PATH}/`)) return true;
  try {
    const decoded = decodeURIComponent(path);
    return decoded === MCP_EXACT_PATH || decoded.startsWith(`${MCP_EXACT_PATH}/`);
  } catch {
    return false;
  }
}

function collectRawHeaderValues(rawHeaders, lowerName) {
  const values = [];
  if (!Array.isArray(rawHeaders)) return values;
  for (let i = 0; i + 1 < rawHeaders.length; i += 2) {
    if (String(rawHeaders[i]).toLowerCase() === lowerName) {
      values.push(String(rawHeaders[i + 1]));
    }
  }
  return values;
}

function hasWebsocketUpgradeHeaders(request) {
  const headers = request.headers ?? {};
  if (
    headers.upgrade !== undefined ||
    headers["sec-websocket-key"] !== undefined ||
    headers["sec-websocket-version"] !== undefined ||
    headers["sec-websocket-protocol"] !== undefined
  ) {
    return true;
  }
  const conn = headers.connection;
  if (typeof conn === "string") {
    return conn
      .split(",")
      .map((t) => t.trim().toLowerCase())
      .includes("upgrade");
  }
  return false;
}

function validateAsciiToken(token, label) {
  if (typeof token !== "string" || token.length === 0 || token.length > MAX_GATEWAY_TOKEN_BYTES) {
    throw new Error(`${label} must be a non-empty bounded ASCII token`);
  }
  for (let i = 0; i < token.length; i += 1) {
    const code = token.charCodeAt(i);
    if (code < 0x21 || code > 0x7e) {
      throw new Error(`${label} contains invalid header characters`);
    }
  }
  return token;
}

function assertNoSymlinksOrTraversal(filePath) {
  if (typeof filePath !== "string" || !filePath.startsWith("/") || filePath.includes("\0")) {
    throw new Error("gateway token path must be an absolute POSIX path");
  }
  const parts = filePath.split("/").filter((part) => part.length > 0);
  if (parts.length === 0 || parts.some((part) => part === "." || part === "..")) {
    throw new Error("gateway token path must not contain relative traversal");
  }
  let current = "";
  for (const part of parts) {
    current += `/${part}`;
    const st = lstatSync(current);
    if (st.isSymbolicLink()) {
      throw new Error("gateway token path must not traverse a symbolic link");
    }
  }
}

/**
 * Load a private 0600 regular gateway attestation token file once at startup.
 * Never echoes token contents in error messages.
 */
export function loadPrivateGatewayToken(filePath) {
  assertNoSymlinksOrTraversal(filePath);
  const flags =
    fsConstants.O_RDONLY |
    (fsConstants.O_NOFOLLOW ?? 0) |
    (fsConstants.O_NONBLOCK ?? 0);
  const fd = openSync(filePath, flags);
  try {
    const st = fstatSync(fd);
    if (!st.isFile()) {
      throw new Error("gateway token path must be a regular file");
    }
    if (st.nlink !== 1) {
      throw new Error("gateway token file must have exactly one hard link");
    }
    if (typeof process.getuid === "function" && st.uid !== process.getuid()) {
      throw new Error("gateway token file is not owned by the gateway process UID");
    }
    if ((st.mode & 0o777) !== 0o600) {
      throw new Error("gateway token file must have mode 0600");
    }
    if (st.size > MAX_GATEWAY_TOKEN_BYTES) {
      throw new Error("gateway token file exceeds size bound");
    }
    const buf = Buffer.alloc(MAX_GATEWAY_TOKEN_BYTES + 1);
    const bytesRead = readSync(fd, buf, 0, buf.length, 0);
    if (bytesRead > MAX_GATEWAY_TOKEN_BYTES) {
      throw new Error("gateway token file exceeded size bound during read");
    }
    const trimmed = buf.subarray(0, bytesRead).toString("utf8").trim();
    return validateAsciiToken(trimmed, "gateway token");
  } finally {
    closeSync(fd);
  }
}

/**
 * Strip all MCP/API secret environment variables before spawning the Next child.
 */
export function sanitizeNextChildEnv(env) {
  const sanitized = { ...env };
  for (const key of NEXT_CHILD_STRIPPED_ENV_KEYS) {
    delete sanitized[key];
  }
  return sanitized;
}

function writeJsonError(response, status, code, message) {
  const body = JSON.stringify({ code, message });
  response.writeHead(status, {
    "content-type": "application/json",
    "cache-control": "no-store",
    "x-content-type-options": "nosniff",
    "content-length": Buffer.byteLength(body),
  });
  response.end(body);
}

function stripMcpProxyHeaders(request) {
  delete request.headers[GATEWAY_ATTESTATION_HEADER];
  delete request.headers.forwarded;
  for (const key of Object.keys(request.headers)) {
    if (key.toLowerCase().startsWith("x-forwarded-")) {
      delete request.headers[key];
    }
  }
}

function parsePublicPort(raw) {
  const num = Number(raw);
  if (!Number.isInteger(num) || num < 1 || num > 65535) {
    throw new Error("FULLMAG_MCP_PUBLIC_PORT must be an integer between 1 and 65535");
  }
  return num;
}

export function createDevGateway({
  apiTarget,
  nextTarget,
  mcpProfile = "off",
  mcpPublicPort,
  mcpGatewayToken,
}) {
  if (mcpProfile !== "off" && mcpProfile !== "observer.v1") {
    throw new Error(`Unsupported MCP profile: ${String(mcpProfile)}`);
  }

  let allowedMcpHosts = null;
  let allowedMcpOrigins = null;
  let validatedGatewayToken = null;
  if (mcpProfile === "observer.v1") {
    const port = parsePublicPort(mcpPublicPort);
    validatedGatewayToken = validateAsciiToken(mcpGatewayToken, "mcpGatewayToken");
    allowedMcpHosts = new Set([`127.0.0.1:${port}`, `localhost:${port}`]);
    allowedMcpOrigins = new Set([`http://127.0.0.1:${port}`, `http://localhost:${port}`]);
  }

  const proxy = new ProxyServer({});
  function options(request) {
    if (!isApiRequest(request.url)) return { target: nextTarget };
    delete request.headers[GATEWAY_ATTESTATION_HEADER];
    return {
      target: apiTarget,
      changeOrigin: true,
      headers: { "x-forwarded-host": request.headers.host ?? "" },
    };
  }

  // Propagate disconnects even after httpxy finishes reading the client body.
  proxy.on("proxyReq", (upstream, _request, response) => {
    response.once("close", () => upstream.destroy());
  });
  proxy.on("proxyRes", (upstream, _request, response) => {
    if (response.destroyed) upstream.destroy();
    else response.once("close", () => upstream.destroy());
  });

  const server = createServer((request, response) => {
    if (isExactMcpPath(request.url)) {
      if (hasWebsocketUpgradeHeaders(request)) {
        writeJsonError(response, 403, "mcp_websocket_forbidden", "WebSocket upgrades are forbidden on /v2/mcp");
        return;
      }

      if (mcpProfile === "observer.v1") {
        // Validate raw Host & Origin strictly BEFORE httpxy applies changeOrigin.
        const rawHosts = collectRawHeaderValues(request.rawHeaders, "host");
        if (rawHosts.length !== 1) {
          writeJsonError(response, 403, "mcp_host_rejected", "missing or duplicate Host header on /v2/mcp");
          return;
        }
        const normalizedHost = rawHosts[0].trim().toLowerCase();
        if (!allowedMcpHosts.has(normalizedHost)) {
          writeJsonError(response, 403, "mcp_host_rejected", "disallowed Host header on /v2/mcp");
          return;
        }

        const rawOrigins = collectRawHeaderValues(request.rawHeaders, "origin");
        if (rawOrigins.length > 1) {
          writeJsonError(response, 403, "mcp_origin_rejected", "duplicate Origin header on /v2/mcp");
          return;
        }
        if (rawOrigins.length === 1) {
          const normalizedOrigin = rawOrigins[0].trim().toLowerCase();
          if (normalizedOrigin === "null" || !allowedMcpOrigins.has(normalizedOrigin)) {
            writeJsonError(response, 403, "mcp_origin_rejected", "disallowed Origin header on /v2/mcp");
            return;
          }
        }

        stripMcpProxyHeaders(request);
        response.setHeader("x-content-type-options", "nosniff");
        const mcpUpstream = {
          target: apiTarget,
          changeOrigin: true,
          proxyTimeout: API_PROXY_TIMEOUT_MS,
          headers: {
            "x-forwarded-host": normalizedHost,
            [GATEWAY_ATTESTATION_HEADER]: validatedGatewayToken,
          },
        };
        proxy.web(request, response, mcpUpstream).catch((error) => {
          if (response.destroyed) return;
          if (response.headersSent) response.destroy(error);
          else response.writeHead(502).end("Bad Gateway");
        });
        return;
      }

      // Profile OFF: forward exact /v2/mcp to backend (NEVER Next HTML) with
      // client proxy/attestation headers stripped so backend emits JSON 404.
      stripMcpProxyHeaders(request);
      response.setHeader("x-content-type-options", "nosniff");
      const offUpstream = {
        target: apiTarget,
        changeOrigin: true,
        proxyTimeout: API_PROXY_TIMEOUT_MS,
      };
      proxy.web(request, response, offUpstream).catch((error) => {
        if (response.destroyed) return;
        if (response.headersSent) response.destroy(error);
        else response.writeHead(502).end("Bad Gateway");
      });
      return;
    }

    const upstream = options(request);
    if (upstream.target === apiTarget) {
      upstream.proxyTimeout = API_PROXY_TIMEOUT_MS;
      response.setHeader("x-content-type-options", "nosniff");
    }
    proxy.web(request, response, upstream).catch((error) => {
      if (response.destroyed) return;
      if (response.headersSent) response.destroy(error);
      else response.writeHead(502).end("Bad Gateway");
    });
  });

  server.on("upgrade", (request, socket, head) => {
    if (isMcpOrSubpath(request.url)) {
      const body = JSON.stringify({
        code: "mcp_websocket_forbidden",
        message: "WebSocket upgrades are forbidden on /v2/mcp",
      });
      socket.end(
        "HTTP/1.1 403 Forbidden\r\n" +
          "Content-Type: application/json\r\n" +
          "Cache-Control: no-store\r\n" +
          `Content-Length: ${Buffer.byteLength(body)}\r\n` +
          "Connection: close\r\n\r\n" +
          body,
      );
      return;
    }
    proxy.ws(request, socket, options(request), head).catch(() => socket.destroy());
  });
  return server;
}

function loadGatewayMcpConfig(env) {
  const rawProfile = (env.FULLMAG_MCP_PROFILE ?? "off").trim() || "off";
  if (rawProfile !== "off" && rawProfile !== "observer.v1") {
    throw new Error(`Unsupported FULLMAG_MCP_PROFILE: ${rawProfile}`);
  }
  if (rawProfile === "off") {
    return { mcpProfile: "off" };
  }
  const mcpPublicPort = parsePublicPort(env.FULLMAG_MCP_PUBLIC_PORT ?? env.FULLMAG_WEB_PUBLIC_PORT);
  const tokenFile = (env.FULLMAG_MCP_GATEWAY_TOKEN_FILE ?? "").trim();
  if (!tokenFile) {
    throw new Error("FULLMAG_MCP_GATEWAY_TOKEN_FILE is required when FULLMAG_MCP_PROFILE=observer.v1");
  }
  const mcpGatewayToken = loadPrivateGatewayToken(tokenFile);
  return { mcpProfile: "observer.v1", mcpPublicPort, mcpGatewayToken };
}

function startGateway([port, nextPort, apiTarget, nextCommand, ...nextArgs]) {
  const mcpConfig = loadGatewayMcpConfig(process.env);
  const server = createDevGateway({
    apiTarget,
    nextTarget: `http://127.0.0.1:${nextPort}`,
    ...mcpConfig,
  });
  server.once("error", (error) => {
    console.error("Control Room development gateway:", error.message);
    process.exit(1);
  });
  server.listen(Number(port), "0.0.0.0", () => {
    // The container supervisor owns the process group, including the Next child.
    // Strip all MCP/API secret env vars so Next never inherits gateway tokens.
    const childEnv = sanitizeNextChildEnv(process.env);
    const next = spawn(nextCommand, nextArgs, { stdio: "inherit", env: childEnv });
    next.once("error", (error) => {
      console.error("Control Room Next development server:", error.message);
      process.exit(1);
    });
    next.once("exit", (code) => process.exit(code ?? 1));
  });
}

if (import.meta.main) startGateway(process.argv.slice(2));

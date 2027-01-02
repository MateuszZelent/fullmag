import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { chmodSync, mkdtempSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { createServer, request as httpRequest } from "node:http";
import { createConnection } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { once } from "node:events";
import { test } from "node:test";
import {
  createDevGateway,
  loadPrivateGatewayToken,
  sanitizeNextChildEnv,
} from "./docker-dev-gateway.mjs";

async function listen(t, server) {
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => {
    server.close();
    server.closeAllConnections();
  });
  return `http://127.0.0.1:${server.address().port}`;
}

test("same-origin API streams to the backend while Next is waiting on a page", async (t) => {
  const { promise: pageReceived, resolve: markPageReceived } = Promise.withResolvers();
  const { promise: pageReady, resolve: finishPage } = Promise.withResolvers();
  t.after(finishPage);
  const next = await listen(t, createServer(async (request, response) => {
    markPageReceived(request.url);
    await pageReady;
    response.end("Control Room");
  }));
  const backend = await listen(t, createServer(async (request, response) => {
    const chunks = [];
    for await (const chunk of request) chunks.push(chunk);
    response.setHeader("content-type", "application/octet-stream");
    response.setHeader("x-observed-path", request.url);
    response.setHeader("x-observed-method", request.method);
    response.setHeader("x-observed-host", request.headers.host);
    response.setHeader("x-observed-forwarded-host", request.headers["x-forwarded-host"]);
    response.setHeader("x-observed-scope", request.headers["x-fullmag-session-scope"]);
    response.end(Buffer.concat(chunks));
  }));
  const gateway = await listen(t, createDevGateway({ apiTarget: backend, nextTarget: next }));

  const page = fetch(`${gateway}/session/working-session`, { signal: AbortSignal.timeout(4000) });
  assert.equal(await pageReceived, "/session/working-session");
  const payload = Uint8Array.of(0, 1, 128, 255);
  const resource = "/v2/sessions/current/example?q=%2F%2B";
  const response = await fetch(gateway + resource, {
    method: "POST",
    body: payload,
    headers: {
      "content-type": "application/octet-stream",
      "x-forwarded-host": "untrusted.example",
      "x-fullmag-session-scope": "session=working-session",
    },
    signal: AbortSignal.timeout(1500),
  });

  assert.equal(response.status, 200);
  assert.equal(response.headers.get("content-type"), "application/octet-stream");
  assert.equal(response.headers.get("x-observed-path"), resource);
  assert.equal(response.headers.get("x-observed-method"), "POST");
  assert.equal(response.headers.get("x-observed-host"), new URL(backend).host);
  assert.equal(response.headers.get("x-observed-forwarded-host"), new URL(gateway).host);
  assert.equal(response.headers.get("x-observed-scope"), "session=working-session");
  assert.deepEqual(new Uint8Array(await response.arrayBuffer()), payload);
  finishPage();
  assert.equal(await (await page).text(), "Control Room");
});

test("WebSocket upgrades reach the API and HMR upstreams separately", async (t) => {
  const received = [];
  function upstream(label) {
    const server = createServer();
    server.on("upgrade", (request, socket) => {
      received.push([label, request.url, request.headers.host]);
      const accept = createHash("sha1")
        .update(request.headers["sec-websocket-key"] + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11")
        .digest("base64");
      socket.write(
        "HTTP/1.1 101 Switching Protocols\r\n" +
        "Connection: Upgrade\r\nUpgrade: websocket\r\n" +
        `Sec-WebSocket-Accept: ${accept}\r\n\r\n`,
      );
      socket.end(Buffer.from([0x88, 0]));
    });
    return server;
  }

  const backend = await listen(t, upstream("API"));
  const next = await listen(t, upstream("Next"));
  const gateway = await listen(t, createDevGateway({ apiTarget: backend, nextTarget: next }));
  for (const path of ["/v2/sessions/current/events/ws", "/_next/webpack-hmr?token=hmr"]) {
    const ws = new WebSocket(gateway.replace("http:", "ws:") + path);
    await once(ws, "open");
    if (ws.readyState !== WebSocket.CLOSED) await once(ws, "close");
  }
  assert.deepEqual(received, [
    ["API", "/v2/sessions/current/events/ws", new URL(backend).host],
    ["Next", "/_next/webpack-hmr?token=hmr", new URL(gateway).host],
  ]);
});

function rawHttpRequest(port, rawRequestText) {
  return new Promise((resolve, reject) => {
    const socket = createConnection({ host: "127.0.0.1", port }, () => {
      socket.write(rawRequestText);
    });
    const chunks = [];
    socket.on("data", (chunk) => chunks.push(chunk));
    socket.on("end", () => resolve(Buffer.concat(chunks).toString("utf8")));
    socket.on("error", reject);
    socket.setTimeout(3000, () => {
      socket.destroy(new Error("rawHttpRequest timed out"));
    });
  });
}

function sendHttp({ port, method = "POST", path, headers = {}, body = "" }) {
  return new Promise((resolve, reject) => {
    const req = httpRequest(
      {
        host: "127.0.0.1",
        port,
        method,
        path,
        headers,
      },
      (res) => {
        const chunks = [];
        res.on("data", (chunk) => chunks.push(chunk));
        res.on("end", () =>
          resolve({
            status: res.statusCode,
            headers: res.headers,
            body: Buffer.concat(chunks).toString("utf8"),
          }),
        );
      },
    );
    req.on("error", reject);
    req.setTimeout(3000, () => req.destroy(new Error("sendHttp timed out")));
    if (body) req.write(body);
    req.end();
  });
}

test("origin_checked_before_rewrite", async (t) => {
  const TEST_PORT = 3271;
  const TEST_GW_TOKEN = "a".repeat(64);
  const backendCalls = [];
  const nextCalls = [];

  const next = await listen(
    t,
    createServer((request, response) => {
      nextCalls.push({ method: request.method, url: request.url });
      response.setHeader("content-type", "text/html");
      response.end("<html>Next fallback</html>");
    }),
  );

  const backend = await listen(
    t,
    createServer(async (request, response) => {
      const chunks = [];
      for await (const chunk of request) chunks.push(chunk);
      backendCalls.push({
        method: request.method,
        url: request.url,
        headers: { ...request.headers },
        body: Buffer.concat(chunks).toString("utf8"),
      });
      response.setHeader("content-type", "application/json");
      response.end(JSON.stringify({ ok: true }));
    }),
  );

  const gatewayServer = createDevGateway({
    apiTarget: backend,
    nextTarget: next,
    mcpProfile: "observer.v1",
    mcpPublicPort: TEST_PORT,
    mcpGatewayToken: TEST_GW_TOKEN,
  });
  await listen(t, gatewayServer);
  const gwPort = gatewayServer.address().port;

  // 1. Foreign Origin is rejected BEFORE changeOrigin and NEVER reaches backend or Next.
  const foreignOrigin = await sendHttp({
    port: gwPort,
    path: "/v2/mcp",
    headers: {
      host: `127.0.0.1:${TEST_PORT}`,
      origin: `http://evil.example:${TEST_PORT}`,
      "content-type": "application/json",
    },
    body: "{}",
  });
  assert.equal(foreignOrigin.status, 403);
  assert.equal(backendCalls.length, 0);
  assert.equal(nextCalls.length, 0);

  // 2. Null Origin and wrong-port Origin fail closed before reaching backend.
  for (const badOrigin of ["null", "NULL", "http://127.0.0.1:9999", `https://127.0.0.1:${TEST_PORT}`]) {
    const resp = await sendHttp({
      port: gwPort,
      path: "/v2/mcp",
      headers: {
        host: `127.0.0.1:${TEST_PORT}`,
        origin: badOrigin,
        "content-type": "application/json",
      },
      body: "{}",
    });
    assert.equal(resp.status, 403, `expected 403 for Origin=${badOrigin}`);
    assert.equal(backendCalls.length, 0);
  }

  // 3. Duplicate Origin fails closed before reaching backend.
  const dupOriginRaw = await rawHttpRequest(
    gwPort,
    `POST /v2/mcp HTTP/1.1\r\n` +
      `Host: 127.0.0.1:${TEST_PORT}\r\n` +
      `Origin: http://127.0.0.1:${TEST_PORT}\r\n` +
      `Origin: http://127.0.0.1:${TEST_PORT}\r\n` +
      `Content-Type: application/json\r\n` +
      `Content-Length: 2\r\n` +
      `Connection: close\r\n\r\n{}`,
  );
  assert.match(dupOriginRaw, /^HTTP\/1\.1 403 /);
  assert.equal(backendCalls.length, 0);

  // 4. Foreign Host, wrong-port Host, and duplicate Host fail closed before changeOrigin.
  for (const badHost of [`evil.example:${TEST_PORT}`, "127.0.0.1:9999", "backend:8081"]) {
    const resp = await sendHttp({
      port: gwPort,
      path: "/v2/mcp",
      headers: {
        host: badHost,
        "content-type": "application/json",
      },
      body: "{}",
    });
    assert.equal(resp.status, 403, `expected 403 for Host=${badHost}`);
    assert.equal(backendCalls.length, 0);
  }

  const dupHostRaw = await rawHttpRequest(
    gwPort,
    `POST /v2/mcp HTTP/1.1\r\n` +
      `Host: 127.0.0.1:${TEST_PORT}\r\n` +
      `Host: localhost:${TEST_PORT}\r\n` +
      `Content-Type: application/json\r\n` +
      `Content-Length: 2\r\n` +
      `Connection: close\r\n\r\n{}`,
  );
  assert.match(dupHostRaw, /^HTTP\/1\.1 (400|403) /);
  assert.equal(backendCalls.length, 0);

  // 5. WebSocket Upgrade on /v2/mcp is blocked at the gateway.
  const wsUpgradeRaw = await rawHttpRequest(
    gwPort,
    `GET /v2/mcp HTTP/1.1\r\n` +
      `Host: 127.0.0.1:${TEST_PORT}\r\n` +
      `Upgrade: websocket\r\n` +
      `Connection: Upgrade\r\n` +
      `Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n` +
      `Sec-WebSocket-Version: 13\r\n\r\n`,
  );
  assert.match(wsUpgradeRaw, /^HTTP\/1\.1 403 /);
  assert.equal(backendCalls.length, 0);
  assert.equal(nextCalls.length, 0);

  // 6. Native client (no Origin) with valid Host reaches backend with stripped client
  //    proxy/attestation headers and injected verified x-forwarded-host + attestation.
  const validNative = await sendHttp({
    port: gwPort,
    path: "/v2/mcp",
    headers: {
      host: `127.0.0.1:${TEST_PORT}`,
      "content-type": "application/json",
      "x-forwarded-host": "spoofed.example:9999",
      "x-forwarded-for": "10.0.0.99",
      "x-forwarded-proto": "https",
      forwarded: "for=10.0.0.99;host=spoofed.example",
      "x-fullmag-dev-gateway-attestation": "client-forged-token",
    },
    body: '{"jsonrpc":"2.0"}',
  });
  assert.equal(validNative.status, 200);
  assert.equal(backendCalls.length, 1);
  assert.equal(backendCalls[0].headers.host, new URL(backend).host);
  assert.equal(backendCalls[0].headers["x-forwarded-host"], `127.0.0.1:${TEST_PORT}`);
  assert.equal(backendCalls[0].headers["x-forwarded-for"], undefined);
  assert.equal(backendCalls[0].headers["x-forwarded-proto"], undefined);
  assert.equal(backendCalls[0].headers.forwarded, undefined);
  assert.equal(backendCalls[0].headers["x-fullmag-dev-gateway-attestation"], TEST_GW_TOKEN);

  // 7. Valid same-origin browser request (localhost:<port>) succeeds and carries attestation.
  const validOrigin = await sendHttp({
    port: gwPort,
    path: "/v2/mcp",
    headers: {
      host: `localhost:${TEST_PORT}`,
      origin: `http://localhost:${TEST_PORT}`,
      "content-type": "application/json",
    },
    body: "{}",
  });
  assert.equal(validOrigin.status, 200);
  assert.equal(backendCalls.length, 2);
  assert.equal(backendCalls[1].headers["x-forwarded-host"], `localhost:${TEST_PORT}`);
  assert.equal(backendCalls[1].headers["x-fullmag-dev-gateway-attestation"], TEST_GW_TOKEN);

  // 8. Client-spoofed attestation on ordinary /v2/* routes is stripped before backend.
  const nonMcp = await sendHttp({
    port: gwPort,
    method: "GET",
    path: "/v2/sessions",
    headers: {
      host: `127.0.0.1:${TEST_PORT}`,
      "x-fullmag-dev-gateway-attestation": "client-forged-token",
    },
  });
  assert.equal(nonMcp.status, 200);
  assert.equal(backendCalls.length, 3);
  assert.equal(backendCalls[2].headers["x-fullmag-dev-gateway-attestation"], undefined);
});

test("mcp off profile forwards /v2/mcp to backend without attestation and strips Next child secrets", async (t) => {
  const backendCalls = [];
  const nextCalls = [];

  const next = await listen(
    t,
    createServer((request, response) => {
      nextCalls.push(request.url);
      response.setHeader("content-type", "text/html");
      response.end("<html>Next HTML</html>");
    }),
  );
  const backend = await listen(
    t,
    createServer((request, response) => {
      backendCalls.push({ url: request.url, headers: { ...request.headers } });
      response.writeHead(404, { "content-type": "application/json" });
      response.end(JSON.stringify({ code: "mcp_disabled", message: "MCP disabled" }));
    }),
  );

  const gatewayServer = createDevGateway({
    apiTarget: backend,
    nextTarget: next,
    mcpProfile: "off",
  });
  await listen(t, gatewayServer);
  const gwPort = gatewayServer.address().port;

  const resp = await sendHttp({
    port: gwPort,
    path: "/v2/mcp",
    headers: {
      host: `127.0.0.1:${gwPort}`,
      "x-fullmag-dev-gateway-attestation": "spoofed",
      "content-type": "application/json",
    },
    body: "{}",
  });
  assert.equal(resp.status, 404);
  assert.match(resp.headers["content-type"] ?? "", /application\/json/);
  assert.equal(nextCalls.length, 0);
  assert.equal(backendCalls.length, 1);
  assert.equal(backendCalls[0].headers["x-fullmag-dev-gateway-attestation"], undefined);

  // Sanitized child env removes all MCP/API secret env vars from Next child.
  const sanitized = sanitizeNextChildEnv({
    NODE_ENV: "development",
    FULLMAG_WEB_PUBLIC_PORT: "3271",
    FULLMAG_MCP_PROFILE: "observer.v1",
    FULLMAG_MCP_PUBLIC_PORT: "3271",
    FULLMAG_MCP_GATEWAY_TOKEN: "secret-gw",
    FULLMAG_MCP_GATEWAY_TOKEN_FILE: "/opt/fullmag/control/mcp-gateway.token",
    FULLMAG_API_AUTH_TOKEN: "secret-api",
    FULLMAG_API_AUTH_TOKEN_FILE: "/opt/fullmag/control/backend/mcp/api-auth.token",
  });
  assert.equal(sanitized.NODE_ENV, "development");
  assert.equal(sanitized.FULLMAG_WEB_PUBLIC_PORT, "3271");
  assert.equal(sanitized.FULLMAG_MCP_GATEWAY_TOKEN, undefined);
  assert.equal(sanitized.FULLMAG_MCP_GATEWAY_TOKEN_FILE, undefined);
  assert.equal(sanitized.FULLMAG_API_AUTH_TOKEN, undefined);
  assert.equal(sanitized.FULLMAG_API_AUTH_TOKEN_FILE, undefined);

  // Private gateway token loader enforces 0600 regular file, no symlink, <= 256 B.
  const dir = mkdtempSync(join(tmpdir(), "fm-gw-tok-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const goodPath = join(dir, "good.token");
  const tokenValue = "b".repeat(64);
  writeFileSync(goodPath, `${tokenValue}\n`, { mode: 0o600 });
  chmodSync(goodPath, 0o600);
  assert.equal(loadPrivateGatewayToken(goodPath), tokenValue);

  const loosePath = join(dir, "loose.token");
  writeFileSync(loosePath, `${tokenValue}\n`, { mode: 0o644 });
  chmodSync(loosePath, 0o644);
  assert.throws(() => loadPrivateGatewayToken(loosePath));

  const linkPath = join(dir, "link.token");
  symlinkSync(goodPath, linkPath);
  assert.throws(() => loadPrivateGatewayToken(linkPath));

  const bigPath = join(dir, "big.token");
  writeFileSync(bigPath, "c".repeat(300), { mode: 0o600 });
  chmodSync(bigPath, 0o600);
  assert.throws(() => loadPrivateGatewayToken(bigPath));
});

import { createHash, generateKeyPairSync, sign } from "node:crypto";
import http from "node:http";
import https from "node:https";
import { PassThrough } from "node:stream";
import { describe, expect, it } from "vitest";

import { proxyWebSocketUpgrade } from "../dev-server.mjs";

const WS_GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

function derLength(length) {
  if (length < 0x80) return Buffer.from([length]);
  const bytes = [];
  let remaining = length;
  while (remaining > 0) {
    bytes.unshift(remaining & 0xff);
    remaining >>= 8;
  }
  return Buffer.from([0x80 | bytes.length, ...bytes]);
}

function derTag(tag, content) {
  return Buffer.concat([Buffer.from([tag]), derLength(content.length), content]);
}

function derSequence(items) {
  return derTag(0x30, Buffer.concat(items));
}

function derSet(items) {
  return derTag(0x31, Buffer.concat(items));
}

function derInteger(bytes) {
  const buf = Buffer.from(bytes);
  const needsZero = (buf[0] & 0x80) !== 0;
  return derTag(0x02, needsZero ? Buffer.concat([Buffer.from([0x00]), buf]) : buf);
}

function derBitString(bytes) {
  return derTag(0x03, Buffer.concat([Buffer.from([0x00]), bytes]));
}

function derOctetString(bytes) {
  return derTag(0x04, bytes);
}

function derOid(dotString) {
  const parts = dotString.split(".").map(Number);
  const encoded = [parts[0] * 40 + parts[1]];
  for (let i = 2; i < parts.length; i += 1) {
    let value = parts[i];
    const stack = [value & 0x7f];
    value >>= 7;
    while (value > 0) {
      stack.unshift((value & 0x7f) | 0x80);
      value >>= 7;
    }
    encoded.push(...stack);
  }
  return derTag(0x06, Buffer.from(encoded));
}

function derUtcTime(date) {
  const pad = (n) => String(n).padStart(2, "0");
  const text =
    `${String(date.getUTCFullYear()).slice(-2)}` +
    `${pad(date.getUTCMonth() + 1)}` +
    `${pad(date.getUTCDate())}` +
    `${pad(date.getUTCHours())}` +
    `${pad(date.getUTCMinutes())}` +
    `${pad(date.getUTCSeconds())}Z`;
  return derTag(0x17, Buffer.from(text, "ascii"));
}

function createEphemeralLoopbackTlsCredentials() {
  const { privateKey, publicKey } = generateKeyPairSync("ec", {
    namedCurve: "prime256v1",
  });
  const spkiDer = publicKey.export({ format: "der", type: "spki" });
  const ecdsaWithSha256 = derSequence([derOid("1.2.840.10045.4.3.2")]);
  const commonName = derSequence([
    derSet([
      derSequence([
        derOid("2.5.4.3"),
        derTag(0x0c, Buffer.from("127.0.0.1", "utf8")),
      ]),
    ]),
  ]);

  const now = Date.now();
  const validity = derSequence([
    derUtcTime(new Date(now - 60 * 60 * 1000)),
    derUtcTime(new Date(now + 24 * 60 * 60 * 1000)),
  ]);

  const basicConstraintsExt = derSequence([
    derOid("2.5.29.19"),
    derTag(0x01, Buffer.from([0xff])),
    derOctetString(derSequence([derTag(0x01, Buffer.from([0xff]))])),
  ]);
  const sanExt = derSequence([
    derOid("2.5.29.17"),
    derOctetString(
      derSequence([
        derTag(0x82, Buffer.from("localhost", "ascii")),
        derTag(0x87, Buffer.from([127, 0, 0, 1])),
      ]),
    ),
  ]);
  const extensions = derTag(0xa3, derSequence([basicConstraintsExt, sanExt]));

  const tbsCertificate = derSequence([
    derTag(0xa0, derInteger([2])),
    derInteger([1]),
    ecdsaWithSha256,
    commonName,
    validity,
    commonName,
    spkiDer,
    extensions,
  ]);
  const signature = sign("sha256", tbsCertificate, privateKey);
  const certDer = derSequence([
    tbsCertificate,
    ecdsaWithSha256,
    derBitString(signature),
  ]);
  const b64 = certDer.toString("base64");
  const lines = b64.match(/.{1,64}/g) ?? [];
  const cert = `-----BEGIN CERTIFICATE-----\n${lines.join("\n")}\n-----END CERTIFICATE-----\n`;
  const key = privateKey.export({ format: "pem", type: "pkcs8" });
  return { cert, key };
}

function encodeServerTextFrame(text) {
  const payload = Buffer.from(text, "utf8");
  if (payload.length >= 126) {
    throw new Error("Test frame helper supports payloads < 126 bytes.");
  }
  return Buffer.concat([Buffer.from([0x81, payload.length]), payload]);
}

function attachWebSocketEchoServer(server, eventPayload) {
  let receivedUpgradeUrl = null;
  const openSockets = new Set();
  server.on("upgrade", (req, socket) => {
    receivedUpgradeUrl = req.url ?? null;
    openSockets.add(socket);
    socket.on("close", () => openSockets.delete(socket));
    socket.on("end", () => socket.end());
    socket.on("error", () => socket.destroy());
    const key = req.headers["sec-websocket-key"];
    if (typeof key !== "string") {
      socket.end("HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n");
      return;
    }
    const accept = createHash("sha1")
      .update(`${key}${WS_GUID}`)
      .digest("base64");
    socket.write(
      "HTTP/1.1 101 Switching Protocols\r\n" +
        "Upgrade: websocket\r\n" +
        "Connection: Upgrade\r\n" +
        `Sec-WebSocket-Accept: ${accept}\r\n` +
        "\r\n",
    );
    socket.write(encodeServerTextFrame(JSON.stringify(eventPayload)));
  });
  return {
    getReceivedUpgradeUrl: () => receivedUpgradeUrl,
    destroyAllSockets: () => {
      for (const socket of openSockets) {
        socket.destroy();
      }
      openSockets.clear();
    },
  };
}

function listenServer(server) {
  return new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", () => {
      server.off("error", reject);
      const address = server.address();
      if (!address || typeof address === "string") {
        reject(new Error("Expected TCP address"));
        return;
      }
      resolve(address.port);
    });
  });
}

function closeServer(server) {
  return new Promise((resolve) => {
    server.close(() => resolve());
    server.closeAllConnections?.();
  });
}

function rawUpgradeRequest(port, path) {
  return new Promise((resolve, reject) => {
    const key = Buffer.from("0123456789abcdef").toString("base64");
    const req = http.request({
      hostname: "127.0.0.1",
      port,
      path,
      method: "GET",
      headers: {
        Connection: "Upgrade",
        Upgrade: "websocket",
        "Sec-WebSocket-Key": key,
        "Sec-WebSocket-Version": "13",
      },
    });
    req.on("upgrade", (res, socket, head) => {
      resolve({ kind: "upgrade", statusCode: res.statusCode, socket, head });
    });
    req.on("response", (res) => {
      const chunks = [];
      res.on("data", (chunk) => chunks.push(chunk));
      res.on("end", () => {
        resolve({
          kind: "response",
          statusCode: res.statusCode,
          body: Buffer.concat(chunks).toString("utf8"),
        });
      });
    });
    req.on("error", reject);
    req.end();
  });
}

describe("dev-server proxyWebSocketUpgrade", () => {
  it("completes a real 101 WebSocket upgrade to an HTTPS upstream and relays an event payload end-to-end", async () => {
    const { cert, key } = createEphemeralLoopbackTlsCredentials();
    const upstreamEvent = {
      type: "session_status",
      session_id: "sess-https-1",
      revision: 7,
    };
    const upstream = https.createServer({ cert, key });
    const upstreamInspector = attachWebSocketEchoServer(upstream, upstreamEvent);
    const upstreamPort = await listenServer(upstream);
    const httpsTarget = `https://127.0.0.1:${upstreamPort}`;

    const proxyServer = http.createServer((_req, res) => {
      res.writeHead(200);
      res.end("ok");
    });
    proxyServer.on("upgrade", (req, clientSocket, head) => {
      proxyWebSocketUpgrade(req, clientSocket, head, {
        targetBase: httpsTarget,
        ca: cert,
      });
    });
    const proxyPort = await listenServer(proxyServer);

    try {
      // 1. Verify raw HTTP 101 Switching Protocols upgrade succeeds without ERR_INVALID_PROTOCOL.
      const upgradeResult = await rawUpgradeRequest(
        proxyPort,
        "/v2/sessions/sess-https-1/events/ws",
      );
      expect(upgradeResult.kind).toBe("upgrade");
      expect(upgradeResult.statusCode).toBe(101);
      upgradeResult.socket.destroy();
      expect(upstreamInspector.getReceivedUpgradeUrl()).toBe(
        "/v2/sessions/sess-https-1/events/ws",
      );

      // 2. Verify full RFC 6455 WebSocket client receives the relayed JSON event payload.
      const receivedMessage = await new Promise((resolve, reject) => {
        const ws = new WebSocket(
          `ws://127.0.0.1:${proxyPort}/v2/sessions/sess-https-1/events/ws`,
        );
        const timer = setTimeout(() => {
          ws.close();
          reject(new Error("Timed out waiting for proxied HTTPS WebSocket event"));
        }, 5000);
        ws.addEventListener("message", (event) => {
          clearTimeout(timer);
          ws.close();
          resolve(String(event.data));
        });
        ws.addEventListener("error", () => {
          clearTimeout(timer);
          reject(new Error("WebSocket client errored while connecting via HTTPS proxy"));
        });
      });

      expect(JSON.parse(receivedMessage)).toEqual(upstreamEvent);
    } finally {
      upstreamInspector.destroyAllSockets();
      await closeServer(proxyServer);
      await closeServer(upstream);
    }
  });

  it("preserves default TLS verification (rejectUnauthorized: true) and returns 502 cleanly for untrusted certs", async () => {
    const { cert, key } = createEphemeralLoopbackTlsCredentials();
    const upstream = https.createServer({ cert, key });
    attachWebSocketEchoServer(upstream, { type: "should_not_deliver" });
    const upstreamPort = await listenServer(upstream);

    const proxyServer = http.createServer();
    proxyServer.on("upgrade", (req, clientSocket, head) => {
      // No `ca` passed: production TLS verification must reject the self-signed cert cleanly.
      proxyWebSocketUpgrade(req, clientSocket, head, {
        targetBase: `https://127.0.0.1:${upstreamPort}`,
      });
    });
    const proxyPort = await listenServer(proxyServer);

    try {
      const result = await rawUpgradeRequest(
        proxyPort,
        "/v2/sessions/current/events/ws",
      );
      expect(result.kind).toBe("response");
      expect(result.statusCode).toBe(502);
      expect(result.body).toMatch(/WebSocket proxy failed/i);
    } finally {
      await closeServer(proxyServer);
      await closeServer(upstream);
    }
  });

  it("relays WebSocket upgrades over plain HTTP targets as well", async () => {
    const upstreamEvent = { type: "session_status", session_id: "sess-http-1" };
    const upstream = http.createServer();
    const upstreamInspector = attachWebSocketEchoServer(upstream, upstreamEvent);
    const upstreamPort = await listenServer(upstream);

    const proxyServer = http.createServer();
    proxyServer.on("upgrade", (req, clientSocket, head) => {
      proxyWebSocketUpgrade(req, clientSocket, head, {
        targetBase: `http://127.0.0.1:${upstreamPort}`,
      });
    });
    const proxyPort = await listenServer(proxyServer);

    try {
      const receivedMessage = await new Promise((resolve, reject) => {
        const ws = new WebSocket(
          `ws://127.0.0.1:${proxyPort}/v2/sessions/sess-http-1/events/ws`,
        );
        const timer = setTimeout(() => {
          ws.close();
          reject(new Error("Timed out waiting for proxied HTTP WebSocket event"));
        }, 5000);
        ws.addEventListener("message", (event) => {
          clearTimeout(timer);
          ws.close();
          resolve(String(event.data));
        });
        ws.addEventListener("error", () => {
          clearTimeout(timer);
          reject(new Error("WebSocket client errored while connecting via HTTP proxy"));
        });
      });

      expect(JSON.parse(receivedMessage)).toEqual(upstreamEvent);
    } finally {
      upstreamInspector.destroyAllSockets();
      await closeServer(proxyServer);
      await closeServer(upstream);
    }
  });

  it("rejects unsupported protocols, malformed URLs, and cross-origin targets cleanly without throwing", () => {
    const invalidCases = [
      { reqUrl: "/v2/sessions/current/events/ws", targetBase: "ftp://127.0.0.1:8081" },
      { reqUrl: "/v2/sessions/current/events/ws", targetBase: "ws://127.0.0.1:8081" },
      { reqUrl: "/v2/sessions/current/events/ws", targetBase: ":::not-a-valid-url:::" },
      { reqUrl: "https://evil.example/v2/sessions/current/events/ws", targetBase: "https://127.0.0.1:8081" },
    ];

    for (const testCase of invalidCases) {
      const fakeSocket = new PassThrough();
      const chunks = [];
      fakeSocket.on("data", (chunk) => chunks.push(chunk));

      expect(() =>
        proxyWebSocketUpgrade(
          {
            url: testCase.reqUrl,
            method: "GET",
            headers: { upgrade: "websocket", connection: "Upgrade" },
          },
          fakeSocket,
          Buffer.alloc(0),
          { targetBase: testCase.targetBase },
        ),
      ).not.toThrow();

      const rawResponse = Buffer.concat(chunks).toString("utf8");
      expect(rawResponse).toContain("HTTP/1.1 502 Bad Gateway");
      expect(rawResponse).toContain("WebSocket proxy failed:");
    }
  });
});

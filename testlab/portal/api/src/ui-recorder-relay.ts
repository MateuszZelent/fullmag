import { createHash, randomBytes } from "node:crypto";
import http, { type IncomingMessage } from "node:http";
import https from "node:https";
import type { Socket } from "node:net";
import type { Duplex } from "node:stream";

export const RFC6455_GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
export const DEFAULT_RECORDER_IDLE_TIMEOUT_MS = 15 * 60 * 1000;
export const DEFAULT_LEASE_RENEWAL_THROTTLE_MS = 30 * 1000;
export const DEFAULT_MAX_WS_PAYLOAD_BYTES = 16 * 1024 * 1024; // 16 MiB per browser client frame/message
export const DEFAULT_WORKER_TUNNEL_MAX_WS_PAYLOAD_BYTES = 96 * 1024 * 1024; // 96 MiB for <= 64 MiB binary (.fms Base64) worker tunnel sync

const WS_OPCODE_CONTINUATION = 0x0;
const WS_OPCODE_TEXT = 0x1;
const WS_OPCODE_BINARY = 0x2;
const WS_OPCODE_CLOSE = 0x8;
const WS_OPCODE_PING = 0x9;
const WS_OPCODE_PONG = 0x0a;

export type RelayPayload = string | Buffer;
export type RelaySendFn = (payload: RelayPayload) => void;

export function computeWebSocketAcceptKey(secWebSocketKey: string): string {
  return createHash("sha1")
    .update(`${secWebSocketKey.trim()}${RFC6455_GUID}`, "utf8")
    .digest("base64");
}

export function rejectWebSocketUpgrade(
  socket: Duplex,
  statusCode: number,
  statusText: string,
  message?: string,
): void {
  const body = message ? JSON.stringify({ error: message, status: statusCode }) : "";
  const bodyBuf = Buffer.from(body, "utf8");
  const lines = [
    `HTTP/1.1 ${statusCode} ${statusText}`,
    "Connection: close",
    "Cache-Control: no-store",
    ...(bodyBuf.byteLength > 0
      ? [
          "Content-Type: application/json; charset=utf-8",
          `Content-Length: ${bodyBuf.byteLength}`,
        ]
      : ["Content-Length: 0"]),
    "",
    "",
  ];
  try {
    socket.write(lines.join("\r\n"));
    if (bodyBuf.byteLength > 0) {
      socket.write(bodyBuf);
    }
    socket.end();
    setTimeout(() => {
      if (!socket.destroyed) {
        socket.destroy();
      }
    }, 25).unref?.();
  } catch {
    socket.destroy();
  }
}

export interface Rfc6455ConnectionOptions {
  readonly maskOutgoing: boolean;
  readonly requireMaskedIncoming: boolean;
  readonly maxPayloadBytes?: number;
}

export class Rfc6455WebSocketConnection {
  private readonly socket: Duplex;
  private readonly maskOutgoing: boolean;
  private readonly requireMaskedIncoming: boolean;
  private readonly maxPayloadBytes: number;
  private rxBuffer: Buffer = Buffer.alloc(0);
  private fragmentOpcode: number | null = null;
  private fragmentChunks: Buffer[] = [];
  private fragmentTotalBytes = 0;
  private closed = false;
  private closeSent = false;

  private readonly messageListeners = new Set<(message: string | Buffer, isBinary: boolean) => void>();
  private readonly closeListeners = new Set<(code: number, reason: string) => void>();
  private readonly errorListeners = new Set<(error: Error) => void>();

  constructor(socket: Duplex, head: Buffer | undefined, options: Rfc6455ConnectionOptions) {
    this.socket = socket;
    this.maskOutgoing = options.maskOutgoing;
    this.requireMaskedIncoming = options.requireMaskedIncoming;
    this.maxPayloadBytes = options.maxPayloadBytes ?? DEFAULT_MAX_WS_PAYLOAD_BYTES;

    const netSock = socket as Socket;
    if (typeof netSock.setNoDelay === "function") {
      netSock.setNoDelay(true);
    }

    socket.on("data", (chunk: Buffer) => {
      this.onSocketData(chunk);
    });
    socket.on("end", () => {
      this.finalizeClose(1006, "socket_ended");
    });
    socket.on("close", () => {
      this.finalizeClose(1000, "socket_closed");
    });
    socket.on("error", (err: Error) => {
      for (const listener of this.errorListeners) {
        listener(err);
      }
      this.finalizeClose(1006, err.message);
    });

    if (head && head.byteLength > 0) {
      this.onSocketData(head);
    }
  }

  get isOpen(): boolean {
    return !this.closed && !this.closeSent;
  }

  onMessage(listener: (message: string | Buffer, isBinary: boolean) => void): () => void {
    this.messageListeners.add(listener);
    return () => {
      this.messageListeners.delete(listener);
    };
  }

  onClose(listener: (code: number, reason: string) => void): () => void {
    this.closeListeners.add(listener);
    return () => {
      this.closeListeners.delete(listener);
    };
  }

  onError(listener: (error: Error) => void): () => void {
    this.errorListeners.add(listener);
    return () => {
      this.errorListeners.delete(listener);
    };
  }

  sendText(text: string): void {
    if (!this.isOpen) return;
    this.writeFrame(WS_OPCODE_TEXT, Buffer.from(text, "utf8"));
  }

  sendBinary(data: Buffer | Uint8Array): void {
    if (!this.isOpen) return;
    const buf = Buffer.isBuffer(data) ? data : Buffer.from(data);
    this.writeFrame(WS_OPCODE_BINARY, buf);
  }

  sendPayload(payload: RelayPayload): void {
    if (typeof payload === "string") {
      this.sendText(payload);
    } else {
      this.sendBinary(payload);
    }
  }

  ping(payload: Buffer = Buffer.alloc(0)): void {
    if (!this.isOpen) return;
    this.writeFrame(WS_OPCODE_PING, payload.subarray(0, 125));
  }

  close(code = 1000, reason = ""): void {
    if (this.closed) return;
    if (!this.closeSent) {
      this.closeSent = true;
      const reasonBuf = Buffer.from(reason, "utf8").subarray(0, 123);
      const body = Buffer.allocUnsafe(2 + reasonBuf.byteLength);
      body.writeUInt16BE(code, 0);
      reasonBuf.copy(body, 2);
      try {
        this.writeFrame(WS_OPCODE_CLOSE, body, true);
        this.socket.end();
        setTimeout(() => {
          if (!this.socket.destroyed) {
            this.socket.destroy();
          }
        }, 25).unref?.();
      } catch {
        this.socket.destroy();
      }
    }
    this.finalizeClose(code, reason);
  }

  destroy(): void {
    this.finalizeClose(1001, "going_away");
    if (!this.socket.destroyed) {
      this.socket.destroy();
    }
  }

  private finalizeClose(code: number, reason: string): void {
    if (this.closed) return;
    this.closed = true;
    this.rxBuffer = Buffer.alloc(0);
    this.fragmentChunks = [];
    this.fragmentTotalBytes = 0;
    this.fragmentOpcode = null;
    for (const listener of this.closeListeners) {
      try {
        listener(code, reason);
      } catch {
        // Ignore listener errors during teardown
      }
    }
  }

  private writeFrame(opcode: number, payload: Buffer, allowWhenClosing = false): void {
    if (this.closed || (this.closeSent && !allowWhenClosing)) return;

    const len = payload.byteLength;
    const maskFlag = this.maskOutgoing ? 0x80 : 0x00;
    let headerLen = 2;
    if (len >= 126 && len <= 0xffff) {
      headerLen = 4;
    } else if (len > 0xffff) {
      headerLen = 10;
    }
    const maskKey = this.maskOutgoing ? randomBytes(4) : null;
    const totalHeaderLen = headerLen + (maskKey ? 4 : 0);
    const frame = Buffer.allocUnsafe(totalHeaderLen + len);

    frame[0] = 0x80 | (opcode & 0x0f);
    if (len < 126) {
      frame[1] = maskFlag | len;
    } else if (len <= 0xffff) {
      frame[1] = maskFlag | 126;
      frame.writeUInt16BE(len, 2);
    } else {
      frame[1] = maskFlag | 127;
      frame.writeBigUInt64BE(BigInt(len), 2);
    }

    if (maskKey) {
      maskKey.copy(frame, headerLen);
      for (let i = 0; i < len; i += 1) {
        frame[totalHeaderLen + i] = payload[i]! ^ maskKey[i & 3]!;
      }
    } else {
      payload.copy(frame, totalHeaderLen);
    }

    try {
      this.socket.write(frame);
    } catch {
      this.socket.destroy();
    }
  }

  private onSocketData(chunk: Buffer): void {
    if (this.closed) return;
    this.rxBuffer =
      this.rxBuffer.byteLength === 0 ? chunk : Buffer.concat([this.rxBuffer, chunk]);

    while (!this.closed && this.rxBuffer.byteLength >= 2) {
      const b0 = this.rxBuffer[0]!;
      const b1 = this.rxBuffer[1]!;

      const fin = (b0 & 0x80) !== 0;
      const rsv = b0 & 0x70;
      const opcode = b0 & 0x0f;
      const masked = (b1 & 0x80) !== 0;
      let payloadLen = b1 & 0x7f;
      let offset = 2;

      if (rsv !== 0) {
        this.protocolViolation(1002, "Unsupported non-zero RSV bits");
        return;
      }

      if (this.requireMaskedIncoming && !masked) {
        this.protocolViolation(1002, "Client frames must be masked");
        return;
      }

      const isControl = (opcode & 0x08) !== 0;
      if (isControl && (!fin || payloadLen > 125)) {
        this.protocolViolation(1002, "Invalid control frame");
        return;
      }

      if (payloadLen === 126) {
        if (this.rxBuffer.byteLength < 4) return;
        payloadLen = this.rxBuffer.readUInt16BE(2);
        offset = 4;
      } else if (payloadLen === 127) {
        if (this.rxBuffer.byteLength < 10) return;
        const bigLen = this.rxBuffer.readBigUInt64BE(2);
        if (bigLen > BigInt(this.maxPayloadBytes)) {
          this.protocolViolation(1009, "Frame exceeds max payload size");
          return;
        }
        payloadLen = Number(bigLen);
        offset = 10;
      }

      if (payloadLen > this.maxPayloadBytes) {
        this.protocolViolation(1009, "Frame exceeds max payload size");
        return;
      }

      const maskLen = masked ? 4 : 0;
      const totalFrameBytes = offset + maskLen + payloadLen;
      if (this.rxBuffer.byteLength < totalFrameBytes) {
        return;
      }

      const payload = Buffer.allocUnsafe(payloadLen);
      if (masked) {
        const m0 = this.rxBuffer[offset]!;
        const m1 = this.rxBuffer[offset + 1]!;
        const m2 = this.rxBuffer[offset + 2]!;
        const m3 = this.rxBuffer[offset + 3]!;
        const maskArr = [m0, m1, m2, m3];
        const dataStart = offset + 4;
        for (let i = 0; i < payloadLen; i += 1) {
          payload[i] = this.rxBuffer[dataStart + i]! ^ maskArr[i & 3]!;
        }
      } else {
        this.rxBuffer.copy(payload, 0, offset, offset + payloadLen);
      }

      this.rxBuffer =
        this.rxBuffer.byteLength === totalFrameBytes
          ? Buffer.alloc(0)
          : this.rxBuffer.subarray(totalFrameBytes);

      this.dispatchFrame(fin, opcode, payload);
    }
  }

  private protocolViolation(code: number, reason: string): void {
    this.close(code, reason);
    this.socket.destroy();
  }

  private dispatchFrame(fin: boolean, opcode: number, payload: Buffer): void {
    if (opcode === WS_OPCODE_PING) {
      if (this.isOpen) {
        this.writeFrame(WS_OPCODE_PONG, payload);
      }
      return;
    }
    if (opcode === WS_OPCODE_PONG) {
      return;
    }
    if (opcode === WS_OPCODE_CLOSE) {
      let code = 1000;
      let reason = "";
      if (payload.byteLength >= 2) {
        code = payload.readUInt16BE(0);
        reason = payload.subarray(2).toString("utf8");
      }
      this.close(code, reason);
      return;
    }

    if (opcode === WS_OPCODE_CONTINUATION) {
      if (this.fragmentOpcode === null) {
        this.protocolViolation(1002, "Unexpected continuation frame");
        return;
      }
      if (this.fragmentTotalBytes + payload.byteLength > this.maxPayloadBytes) {
        this.protocolViolation(1009, "Fragmented message exceeds max payload size");
        return;
      }
      this.fragmentChunks.push(payload);
      this.fragmentTotalBytes += payload.byteLength;
      if (fin) {
        const full = Buffer.concat(this.fragmentChunks, this.fragmentTotalBytes);
        const origOpcode = this.fragmentOpcode;
        this.fragmentChunks = [];
        this.fragmentTotalBytes = 0;
        this.fragmentOpcode = null;
        this.emitCompleteMessage(origOpcode, full);
      }
      return;
    }

    if (opcode === WS_OPCODE_TEXT || opcode === WS_OPCODE_BINARY) {
      if (this.fragmentOpcode !== null) {
        this.protocolViolation(1002, "Expected continuation frame before new data frame");
        return;
      }
      if (!fin) {
        this.fragmentOpcode = opcode;
        this.fragmentChunks = [payload];
        this.fragmentTotalBytes = payload.byteLength;
        return;
      }
      this.emitCompleteMessage(opcode, payload);
      return;
    }

    this.protocolViolation(1002, `Unsupported opcode ${opcode}`);
  }

  private emitCompleteMessage(opcode: number, payload: Buffer): void {
    const isBinary = opcode === WS_OPCODE_BINARY;
    const message: string | Buffer = isBinary ? payload : payload.toString("utf8");
    for (const listener of this.messageListeners) {
      listener(message, isBinary);
    }
  }
}

export function acceptWebSocketUpgrade(
  req: IncomingMessage,
  socket: Duplex,
  head: Buffer,
  options?: { readonly maxPayloadBytes?: number },
): Rfc6455WebSocketConnection | null {
  const upgradeHeader = String(req.headers.upgrade ?? "").trim().toLowerCase();
  const connectionHeader = String(req.headers.connection ?? "").toLowerCase();
  const versionHeader = String(req.headers["sec-websocket-version"] ?? "").trim();
  const keyHeader =
    typeof req.headers["sec-websocket-key"] === "string"
      ? req.headers["sec-websocket-key"].trim()
      : "";

  if (
    upgradeHeader !== "websocket" ||
    !connectionHeader.includes("upgrade") ||
    versionHeader !== "13" ||
    !keyHeader
  ) {
    rejectWebSocketUpgrade(socket, 400, "Bad Request", "Invalid RFC 6455 WebSocket upgrade headers.");
    return null;
  }

  let decodedKey: Buffer;
  try {
    decodedKey = Buffer.from(keyHeader, "base64");
  } catch {
    decodedKey = Buffer.alloc(0);
  }
  if (decodedKey.byteLength !== 16) {
    rejectWebSocketUpgrade(socket, 400, "Bad Request", "Sec-WebSocket-Key must decode to 16 bytes.");
    return null;
  }

  const acceptKey = computeWebSocketAcceptKey(keyHeader);
  const responseHeaders = [
    "HTTP/1.1 101 Switching Protocols",
    "Upgrade: websocket",
    "Connection: Upgrade",
    `Sec-WebSocket-Accept: ${acceptKey}`,
    "",
    "",
  ].join("\r\n");

  socket.write(responseHeaders);
  return new Rfc6455WebSocketConnection(socket, head, {
    maskOutgoing: false,
    requireMaskedIncoming: true,
    maxPayloadBytes: options?.maxPayloadBytes,
  });
}

export interface ConnectOutboundWebSocketOptions {
  readonly headers?: Readonly<Record<string, string>>;
  readonly maxPayloadBytes?: number;
  readonly timeoutMs?: number;
}

export function connectOutboundWebSocket(
  wsUrl: string,
  options: ConnectOutboundWebSocketOptions = {},
): Promise<Rfc6455WebSocketConnection> {
  return new Promise((resolve, reject) => {
    const parsed = new URL(wsUrl);
    const isSecure = parsed.protocol === "wss:" || parsed.protocol === "https:";
    const transport = isSecure ? https : http;
    const secKey = randomBytes(16).toString("base64");
    const expectedAccept = computeWebSocketAcceptKey(secKey);

    const req = transport.request({
      protocol: isSecure ? "https:" : "http:",
      hostname: parsed.hostname,
      port: parsed.port || (isSecure ? 443 : 80),
      path: `${parsed.pathname}${parsed.search}`,
      method: "GET",
      headers: {
        ...options.headers,
        Connection: "Upgrade",
        Upgrade: "websocket",
        "Sec-WebSocket-Version": "13",
        "Sec-WebSocket-Key": secKey,
      },
      timeout: options.timeoutMs ?? 15_000,
    });

    let settled = false;
    const fail = (err: Error) => {
      if (settled) return;
      settled = true;
      reject(err);
    };

    req.on("upgrade", (res, socket, head) => {
      if (settled) {
        socket.destroy();
        return;
      }
      const actualAccept = String(res.headers["sec-websocket-accept"] ?? "").trim();
      if (actualAccept !== expectedAccept) {
        socket.destroy();
        fail(
          new Error(
            `WS_HANDSHAKE_ACCEPT_MISMATCH: expected '${expectedAccept}', received '${actualAccept}'.`,
          ),
        );
        return;
      }
      settled = true;
      resolve(
        new Rfc6455WebSocketConnection(socket, head, {
          maskOutgoing: true,
          requireMaskedIncoming: false,
          maxPayloadBytes: options.maxPayloadBytes,
        }),
      );
    });

    req.on("response", (res) => {
      const chunks: Buffer[] = [];
      res.on("data", (c: Buffer) => chunks.push(c));
      res.on("end", () => {
        const bodyText = Buffer.concat(chunks).toString("utf8");
        res.socket?.destroy();
        req.destroy();
        fail(
          new Error(
            `WS_UPGRADE_REJECTED: HTTP ${res.statusCode ?? 0} ${res.statusMessage ?? ""} ${bodyText}`.trim(),
          ),
        );
      });
    });

    req.on("timeout", () => {
      req.destroy(new Error("WS_CONNECT_TIMEOUT: WebSocket upgrade timed out."));
    });
    req.on("error", (err) => fail(err instanceof Error ? err : new Error(String(err))));
    req.end();
  });
}

export interface RegisterRelaySessionInput {
  readonly recorderSessionId: string;
  readonly ownerUserId: string;
  readonly idleTimeoutMs?: number;
}

export interface UiRecorderRelayHubOptions {
  readonly defaultIdleTimeoutMs?: number;
  readonly sweepIntervalMs?: number;
  readonly leaseRenewalThrottleMs?: number;
  readonly nowFn?: () => number;
  readonly onIdleExpire?: (recorderSessionId: string) => void;
  readonly onClientActivity?: (recorderSessionId: string) => void;
}

interface RelaySessionState {
  readonly recorderSessionId: string;
  readonly ownerUserId: string;
  readonly idleTimeoutMs: number;
  lastActivityAtMs: number;
  lastLeaseRenewedAtMs: number;
  clientSend: RelaySendFn | null;
  clientClose: (() => void) | null;
  workerSend: RelaySendFn | null;
  workerClose: (() => void) | null;
  frameInFlight: boolean;
  latestQueuedFrame: RelayPayload | null;
  latestSnapshotJson: string | null;
  pendingClientCommands: string[];
}

export class UiRecorderRelayHub {
  private readonly sessions = new Map<string, RelaySessionState>();
  private readonly defaultIdleTimeoutMs: number;
  private readonly leaseRenewalThrottleMs: number;
  private readonly nowFn: () => number;
  private readonly onIdleExpire?: (recorderSessionId: string) => void;
  private readonly onClientActivity?: (recorderSessionId: string) => void;
  private sweepTimer: ReturnType<typeof setInterval> | null = null;

  constructor(options: UiRecorderRelayHubOptions = {}) {
    this.defaultIdleTimeoutMs = options.defaultIdleTimeoutMs ?? DEFAULT_RECORDER_IDLE_TIMEOUT_MS;
    this.leaseRenewalThrottleMs =
      options.leaseRenewalThrottleMs ?? DEFAULT_LEASE_RENEWAL_THROTTLE_MS;
    this.nowFn = options.nowFn ?? (() => Date.now());
    this.onIdleExpire = options.onIdleExpire;
    this.onClientActivity = options.onClientActivity;

    const sweepMs = options.sweepIntervalMs ?? 30_000;
    if (sweepMs > 0 && !options.nowFn) {
      this.sweepTimer = setInterval(() => {
        this.sweepIdleSessions();
      }, sweepMs);
      this.sweepTimer.unref();
    }
  }

  hasSession(recorderSessionId: string): boolean {
    return this.sessions.has(recorderSessionId);
  }

  registerSession(input: RegisterRelaySessionInput): void {
    const id = input.recorderSessionId.trim();
    const owner = input.ownerUserId.trim();
    if (!id || !owner) {
      throw new Error("INVALID_RECORDER_SESSION: recorderSessionId and ownerUserId are required.");
    }
    const now = this.nowFn();
    const existing = this.sessions.get(id);
    if (existing) {
      existing.lastActivityAtMs = now;
      return;
    }
    this.sessions.set(id, {
      recorderSessionId: id,
      ownerUserId: owner,
      idleTimeoutMs: input.idleTimeoutMs ?? this.defaultIdleTimeoutMs,
      lastActivityAtMs: now,
      lastLeaseRenewedAtMs: now,
      clientSend: null,
      clientClose: null,
      workerSend: null,
      workerClose: null,
      frameInFlight: false,
      latestQueuedFrame: null,
      latestSnapshotJson: null,
      pendingClientCommands: [],
    });
  }

  private requireSession(recorderSessionId: string): RelaySessionState {
    const session = this.sessions.get(recorderSessionId);
    if (!session) {
      throw new Error(`RECORDER_SESSION_NOT_FOUND: unknown recorder session '${recorderSessionId}'.`);
    }
    return session;
  }

  private assertOwner(session: RelaySessionState, userId: string): void {
    if (!userId || userId !== session.ownerUserId) {
      throw new Error(
        `FORBIDDEN_RECORDER_OWNER: user '${userId}' is not owner '${session.ownerUserId}' of session '${session.recorderSessionId}'.`,
      );
    }
  }

  attachClient(
    recorderSessionId: string,
    userId: string,
    sendFn: RelaySendFn,
    onForceClose?: () => void,
  ): () => void {
    const session = this.requireSession(recorderSessionId);
    this.assertOwner(session, userId);

    if (session.clientClose && session.clientSend !== sendFn) {
      try {
        session.clientClose();
      } catch {
        // Ignore superseded socket close errors
      }
    }

    session.clientSend = sendFn;
    session.clientClose = onForceClose ?? null;
    session.frameInFlight = false;
    session.lastActivityAtMs = this.nowFn();

    if (session.latestSnapshotJson) {
      sendFn(session.latestSnapshotJson);
    }
    if (session.latestQueuedFrame !== null) {
      const queued = session.latestQueuedFrame;
      session.latestQueuedFrame = null;
      session.frameInFlight = true;
      sendFn(queued);
    }

    return () => {
      const current = this.sessions.get(recorderSessionId);
      if (current && current.clientSend === sendFn) {
        current.clientSend = null;
        current.clientClose = null;
        current.frameInFlight = false;
      }
    };
  }

  attachWorkerTunnel(
    recorderSessionId: string,
    sendFn: RelaySendFn,
    onForceClose?: () => void,
  ): () => void {
    const session = this.requireSession(recorderSessionId);

    if (session.workerClose && session.workerSend !== sendFn) {
      try {
        session.workerClose();
      } catch {
        // Ignore superseded socket close errors
      }
    }

    session.workerSend = sendFn;
    session.workerClose = onForceClose ?? null;
    session.lastActivityAtMs = this.nowFn();

    if (session.pendingClientCommands.length > 0) {
      const pending = session.pendingClientCommands.splice(0, session.pendingClientCommands.length);
      for (const cmd of pending) {
        sendFn(cmd);
      }
    }

    return () => {
      const current = this.sessions.get(recorderSessionId);
      if (current && current.workerSend === sendFn) {
        current.workerSend = null;
        current.workerClose = null;
      }
    };
  }

  /**
   * Single-in-flight screencast frame backpressure:
   * - If 0 frames are un-ACKed and client is connected, delivers immediately and marks 1 in-flight.
   * - While 1 frame is un-ACKed (or before client attaches), overwrites a single `latestQueuedFrame`
   *   slot, dropping stale intermediate frames without unbounded memory buildup.
   * Note: Passive screencast frames intentionally do NOT reset `lastActivityAtMs` so an
   * animated/repainting page never defeats the 15-minute idle session reaper.
   */
  forwardWorkerFrame(recorderSessionId: string, framePayload: RelayPayload): void {
    const session = this.requireSession(recorderSessionId);

    if (session.clientSend && !session.frameInFlight) {
      session.frameInFlight = true;
      session.clientSend(framePayload);
    } else {
      session.latestQueuedFrame = framePayload;
    }
  }

  /**
   * Called when browser client acknowledges rendering the current in-flight screencast frame.
   * Flushes `latestQueuedFrame` if one arrived while busy; otherwise clears `frameInFlight`.
   * Passive `frame_ack` intentionally does NOT reset `lastActivityAtMs`.
   */
  ackClientFrame(recorderSessionId: string): void {
    const session = this.sessions.get(recorderSessionId);
    if (!session) return;

    if (session.clientSend && session.latestQueuedFrame !== null) {
      const nextFrame = session.latestQueuedFrame;
      session.latestQueuedFrame = null;
      session.frameInFlight = true;
      session.clientSend(nextFrame);
    } else {
      session.frameInFlight = false;
    }
  }

  /**
   * Forwards non-frame JSON control / stage / drift events reliably without dropping them,
   * stripping any multi-megabyte `fixtures` map so raw `.fms` archives never leak to `/client`.
   */
  forwardWorkerEvent(recorderSessionId: string, eventJson: string): void {
    const session = this.requireSession(recorderSessionId);
    let sanitizedJson = eventJson;

    try {
      const parsed = JSON.parse(eventJson) as Record<string, unknown>;
      if (parsed && typeof parsed === "object" && "fixtures" in parsed) {
        const { fixtures: _omitFixtures, ...withoutFixtures } = parsed;
        sanitizedJson = JSON.stringify(withoutFixtures);
      }
      if (parsed.type === "session_snapshot" || parsed.type === "stage_sealed") {
        session.latestSnapshotJson = sanitizedJson;
      }
    } catch {
      // Non-JSON text payload; forward as-is
    }

    if (session.clientSend) {
      session.clientSend(sanitizedJson);
    }
  }

  /**
   * Forwards authenticated owner input / recorder commands reliably to the worker tunnel.
   * Passive `frame_ack` messages do not count as user activity; genuine user input & control
   * commands reset `lastActivityAtMs` and trigger throttled SQLite lease renewals.
   */
  forwardClientCommand(recorderSessionId: string, userId: string, commandJson: string): void {
    const session = this.requireSession(recorderSessionId);
    this.assertOwner(session, userId);

    try {
      const parsed = JSON.parse(commandJson) as { type?: unknown };
      if (parsed.type === "frame_ack") {
        this.ackClientFrame(recorderSessionId);
        return;
      }
    } catch {
      // Forward raw message if not JSON
    }

    const now = this.nowFn();
    session.lastActivityAtMs = now;
    if (now - session.lastLeaseRenewedAtMs >= this.leaseRenewalThrottleMs) {
      session.lastLeaseRenewedAtMs = now;
      try {
        this.onClientActivity?.(recorderSessionId);
      } catch {
        // Ignore non-fatal lease touch errors
      }
    }

    if (session.workerSend) {
      session.workerSend(commandJson);
    } else if (session.pendingClientCommands.length < 256) {
      session.pendingClientCommands.push(commandJson);
    }
  }

  sweepIdleSessions(nowMs = this.nowFn()): string[] {
    const expired: string[] = [];
    for (const [id, session] of this.sessions.entries()) {
      if (nowMs - session.lastActivityAtMs >= session.idleTimeoutMs) {
        expired.push(id);
      }
    }
    for (const id of expired) {
      this.closeSession(id);
      this.onIdleExpire?.(id);
    }
    return expired;
  }

  closeSession(recorderSessionId: string): void {
    const session = this.sessions.get(recorderSessionId);
    if (!session) return;
    this.sessions.delete(recorderSessionId);
    try {
      session.clientClose?.();
    } catch {
      // Ignore close error
    }
    try {
      session.workerClose?.();
    } catch {
      // Ignore close error
    }
  }

  closeAll(): void {
    if (this.sweepTimer) {
      clearInterval(this.sweepTimer);
      this.sweepTimer = null;
    }
    for (const id of [...this.sessions.keys()]) {
      this.closeSession(id);
    }
  }
}

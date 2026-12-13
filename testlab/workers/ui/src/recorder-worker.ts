import { createHash, randomBytes } from "node:crypto";
import http from "node:http";
import https from "node:https";
import type { Socket } from "node:net";
import os from "node:os";
import type { Duplex } from "node:stream";

import type { Page } from "@playwright/test";
import type { UiRecorderSessionRecord } from "@testlab/contracts";
import {
  createPlaywrightTrustedClickBridge,
  FullmagRecorderSessionHost,
  GuardianSuite,
  type FullmagRecorderSessionHostOptions,
  type RecorderWireCommand,
  type RecorderWireEvent,
} from "@testlab/playwright";

const RFC6455_GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
const WS_OPCODE_CONTINUATION = 0x0;
const WS_OPCODE_TEXT = 0x1;
const WS_OPCODE_BINARY = 0x2;
const WS_OPCODE_CLOSE = 0x8;
const WS_OPCODE_PING = 0x9;
const WS_OPCODE_PONG = 0x0a;

export interface CdpModifierFlags {
  readonly altKey?: boolean;
  readonly ctrlKey?: boolean;
  readonly metaKey?: boolean;
  readonly shiftKey?: boolean;
}

/**
 * Encodes browser modifier flags into Chrome DevTools Protocol (`Input.dispatch*`)
 * bitmask: `Alt = 1`, `Ctrl = 2`, `Meta/Cmd = 4`, `Shift = 8` (Spec §3.1).
 */
export function encodeCdpInputModifiers(flags: CdpModifierFlags): number {
  let mask = 0;
  if (flags.altKey) mask |= 1;
  if (flags.ctrlKey) mask |= 2;
  if (flags.metaKey) mask |= 4;
  if (flags.shiftKey) mask |= 8;
  return mask;
}

export type RemoteCdpInputEvent =
  | {
      readonly kind: "pointerdown" | "pointermove" | "pointerup";
      readonly x: number;
      readonly y: number;
      readonly button?: number;
      readonly buttons?: number;
      readonly clickCount?: number;
      readonly altKey?: boolean;
      readonly ctrlKey?: boolean;
      readonly metaKey?: boolean;
      readonly shiftKey?: boolean;
    }
  | {
      readonly kind: "wheel";
      readonly x: number;
      readonly y: number;
      readonly deltaX: number;
      readonly deltaY: number;
      readonly altKey?: boolean;
      readonly ctrlKey?: boolean;
      readonly metaKey?: boolean;
      readonly shiftKey?: boolean;
    }
  | {
      readonly kind: "keydown" | "keyup";
      readonly key: string;
      readonly code?: string;
      readonly text?: string;
      readonly windowsVirtualKeyCode?: number;
      readonly altKey?: boolean;
      readonly ctrlKey?: boolean;
      readonly metaKey?: boolean;
      readonly shiftKey?: boolean;
    }
  | {
      readonly kind: "paste";
      readonly text: string;
    };

export interface CdpSessionLike {
  send(method: string, params?: Record<string, unknown>): Promise<unknown>;
  on(event: string, listener: (payload: any) => void): void;
  off?(event: string, listener: (payload: any) => void): void;
  detach?(): Promise<void>;
}

function mapMouseButton(button?: number): "left" | "middle" | "right" | "back" | "forward" | "none" {
  switch (button) {
    case 0:
      return "left";
    case 1:
      return "middle";
    case 2:
      return "right";
    case 3:
      return "back";
    case 4:
      return "forward";
    default:
      return "none";
  }
}

export async function dispatchRemoteInputToCdp(
  cdp: CdpSessionLike,
  event: RemoteCdpInputEvent,
  viewport: { readonly width: number; readonly height: number } = { width: 1440, height: 900 },
): Promise<void> {
  switch (event.kind) {
    case "paste": {
      if (typeof event.text === "string" && event.text.length > 0) {
        await cdp.send("Input.insertText", { text: event.text });
      }
      return;
    }

    case "keydown":
    case "keyup": {
      const modifiers = encodeCdpInputModifiers(event);
      const candidateChar = event.text ?? (event.key.length === 1 ? event.key : undefined);
      const hasPrintableText =
        event.kind === "keydown" &&
        !event.ctrlKey &&
        !event.altKey &&
        !event.metaKey &&
        typeof candidateChar === "string" &&
        candidateChar.length === 1;
      const text = hasPrintableText ? candidateChar : undefined;
      await cdp.send("Input.dispatchKeyEvent", {
        type: event.kind === "keyup" ? "keyUp" : text ? "keyDown" : "rawKeyDown",
        modifiers,
        key: event.key,
        ...(event.code ? { code: event.code } : {}),
        ...(text ? { text, unmodifiedText: text } : {}),
        ...(typeof event.windowsVirtualKeyCode === "number"
          ? {
              windowsVirtualKeyCode: event.windowsVirtualKeyCode,
              nativeVirtualKeyCode: event.windowsVirtualKeyCode,
            }
          : {}),
      });
      return;
    }

    case "wheel": {
      const modifiers = encodeCdpInputModifiers(event);
      const x = Math.max(0, Math.min(viewport.width, Number.isFinite(event.x) ? event.x : 0));
      const y = Math.max(0, Math.min(viewport.height, Number.isFinite(event.y) ? event.y : 0));
      await cdp.send("Input.dispatchMouseEvent", {
        type: "mouseWheel",
        x,
        y,
        modifiers,
        deltaX: Number.isFinite(event.deltaX) ? event.deltaX : 0,
        deltaY: Number.isFinite(event.deltaY) ? event.deltaY : 0,
      });
      return;
    }

    case "pointerdown":
    case "pointermove":
    case "pointerup": {
      const modifiers = encodeCdpInputModifiers(event);
      const x = Math.max(0, Math.min(viewport.width, Number.isFinite(event.x) ? event.x : 0));
      const y = Math.max(0, Math.min(viewport.height, Number.isFinite(event.y) ? event.y : 0));
      const cdpMouseType =
        event.kind === "pointerdown"
          ? "mousePressed"
          : event.kind === "pointerup"
            ? "mouseReleased"
            : "mouseMoved";
      const button =
        event.kind === "pointermove" && event.button === undefined
          ? "none"
          : mapMouseButton(event.button ?? 0);

      await cdp.send("Input.dispatchMouseEvent", {
        type: cdpMouseType,
        x,
        y,
        modifiers,
        button,
        buttons:
          typeof event.buttons === "number"
            ? event.buttons
            : event.kind === "pointerdown"
              ? 1
              : 0,
        clickCount: typeof event.clickCount === "number" ? event.clickCount : 1,
      });
      return;
    }
  }
}

class OutboundTunnelSocket {
  private readonly socket: Duplex;
  private rxBuffer: Buffer = Buffer.alloc(0);
  private fragmentOpcode: number | null = null;
  private fragmentChunks: Buffer[] = [];
  private closed = false;
  private readonly maxPayloadBytes: number;
  private readonly onTextListeners = new Set<(text: string) => void>();
  private readonly onCloseListeners = new Set<() => void>();

  constructor(socket: Duplex, head?: Buffer, maxPayloadBytes = 16 * 1024 * 1024) {
    this.socket = socket;
    this.maxPayloadBytes = maxPayloadBytes;
    const netSock = socket as Socket;
    if (typeof netSock.setNoDelay === "function") {
      netSock.setNoDelay(true);
    }
    socket.on("data", (chunk: Buffer) => this.handleData(chunk));
    socket.on("end", () => this.finishClose());
    socket.on("close", () => this.finishClose());
    socket.on("error", () => this.finishClose());
    if (head && head.byteLength > 0) {
      this.handleData(head);
    }
  }

  get isOpen(): boolean {
    return !this.closed;
  }

  onText(listener: (text: string) => void): () => void {
    this.onTextListeners.add(listener);
    return () => this.onTextListeners.delete(listener);
  }

  onClose(listener: () => void): () => void {
    this.onCloseListeners.add(listener);
    return () => this.onCloseListeners.delete(listener);
  }

  sendText(text: string): void {
    if (this.closed) return;
    this.writeMaskedFrame(WS_OPCODE_TEXT, Buffer.from(text, "utf8"));
  }

  ping(): void {
    if (this.closed) return;
    this.writeMaskedFrame(WS_OPCODE_PING, Buffer.alloc(0));
  }

  close(code = 1000): void {
    if (this.closed) return;
    const body = Buffer.allocUnsafe(2);
    body.writeUInt16BE(code, 0);
    try {
      this.writeMaskedFrame(WS_OPCODE_CLOSE, body);
      this.socket.end();
      setTimeout(() => {
        if (!this.socket.destroyed) {
          this.socket.destroy();
        }
      }, 25).unref?.();
    } catch {
      this.socket.destroy();
    }
    this.finishClose();
  }

  private finishClose(): void {
    if (this.closed) return;
    this.closed = true;
    this.rxBuffer = Buffer.alloc(0);
    this.fragmentChunks = [];
    for (const l of this.onCloseListeners) {
      try {
        l();
      } catch {
        // Ignore teardown errors
      }
    }
  }

  private writeMaskedFrame(opcode: number, payload: Buffer): void {
    const len = payload.byteLength;
    const headerLen = len < 126 ? 2 : len <= 0xffff ? 4 : 10;
    const maskKey = randomBytes(4);
    const frame = Buffer.allocUnsafe(headerLen + 4 + len);
    frame[0] = 0x80 | (opcode & 0x0f);
    if (len < 126) {
      frame[1] = 0x80 | len;
    } else if (len <= 0xffff) {
      frame[1] = 0x80 | 126;
      frame.writeUInt16BE(len, 2);
    } else {
      frame[1] = 0x80 | 127;
      frame.writeBigUInt64BE(BigInt(len), 2);
    }
    maskKey.copy(frame, headerLen);
    const dataOffset = headerLen + 4;
    for (let i = 0; i < len; i += 1) {
      frame[dataOffset + i] = payload[i]! ^ maskKey[i & 3]!;
    }
    try {
      this.socket.write(frame);
    } catch {
      this.socket.destroy();
    }
  }

  private handleData(chunk: Buffer): void {
    if (this.closed) return;
    this.rxBuffer =
      this.rxBuffer.byteLength === 0 ? chunk : Buffer.concat([this.rxBuffer, chunk]);

    while (!this.closed && this.rxBuffer.byteLength >= 2) {
      const b0 = this.rxBuffer[0]!;
      const b1 = this.rxBuffer[1]!;
      const fin = (b0 & 0x80) !== 0;
      const opcode = b0 & 0x0f;
      const masked = (b1 & 0x80) !== 0;
      let len = b1 & 0x7f;
      let offset = 2;

      if (len === 126) {
        if (this.rxBuffer.byteLength < 4) return;
        len = this.rxBuffer.readUInt16BE(2);
        offset = 4;
      } else if (len === 127) {
        if (this.rxBuffer.byteLength < 10) return;
        const big = this.rxBuffer.readBigUInt64BE(2);
        if (big > BigInt(this.maxPayloadBytes)) {
          this.close(1009);
          return;
        }
        len = Number(big);
        offset = 10;
      }
      if (len > this.maxPayloadBytes) {
        this.close(1009);
        return;
      }
      const total = offset + (masked ? 4 : 0) + len;
      if (this.rxBuffer.byteLength < total) return;

      const payload = Buffer.allocUnsafe(len);
      if (masked) {
        const m0 = this.rxBuffer[offset]!;
        const m1 = this.rxBuffer[offset + 1]!;
        const m2 = this.rxBuffer[offset + 2]!;
        const m3 = this.rxBuffer[offset + 3]!;
        const mask = [m0, m1, m2, m3];
        for (let i = 0; i < len; i += 1) {
          payload[i] = this.rxBuffer[offset + 4 + i]! ^ mask[i & 3]!;
        }
      } else {
        this.rxBuffer.copy(payload, 0, offset, offset + len);
      }

      this.rxBuffer =
        this.rxBuffer.byteLength === total ? Buffer.alloc(0) : this.rxBuffer.subarray(total);

      if (opcode === WS_OPCODE_PING) {
        this.writeMaskedFrame(WS_OPCODE_PONG, payload);
      } else if (opcode === WS_OPCODE_CLOSE) {
        this.close(1000);
      } else if (opcode === WS_OPCODE_CONTINUATION && this.fragmentOpcode !== null) {
        this.fragmentChunks.push(payload);
        if (fin) {
          const full = Buffer.concat(this.fragmentChunks);
          this.fragmentChunks = [];
          this.fragmentOpcode = null;
          this.emitText(full.toString("utf8"));
        }
      } else if (opcode === WS_OPCODE_TEXT || opcode === WS_OPCODE_BINARY) {
        if (!fin) {
          this.fragmentOpcode = opcode;
          this.fragmentChunks = [payload];
        } else {
          this.emitText(payload.toString("utf8"));
        }
      }
    }
  }

  private emitText(text: string): void {
    for (const listener of this.onTextListeners) {
      listener(text);
    }
  }
}

function connectWorkerOutboundTunnel(
  wsUrl: string,
  workerBearerToken: string,
): Promise<OutboundTunnelSocket> {
  return new Promise((resolve, reject) => {
    const parsed = new URL(wsUrl);
    const isSecure = parsed.protocol === "wss:" || parsed.protocol === "https:";
    const transport = isSecure ? https : http;
    const secKey = randomBytes(16).toString("base64");
    const expectedAccept = createHash("sha1")
      .update(`${secKey}${RFC6455_GUID}`, "utf8")
      .digest("base64");

    const req = transport.request({
      protocol: isSecure ? "https:" : "http:",
      hostname: parsed.hostname,
      port: parsed.port || (isSecure ? 443 : 80),
      path: `${parsed.pathname}${parsed.search}`,
      method: "GET",
      headers: {
        Authorization: `Bearer ${workerBearerToken}`,
        Connection: "Upgrade",
        Upgrade: "websocket",
        "Sec-WebSocket-Version": "13",
        "Sec-WebSocket-Key": secKey,
      },
      timeout: 15_000,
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
      const accept = String(res.headers["sec-websocket-accept"] ?? "").trim();
      if (accept !== expectedAccept) {
        socket.destroy();
        fail(new Error(`WORKER_TUNNEL_ACCEPT_MISMATCH: expected ${expectedAccept}, got ${accept}`));
        return;
      }
      settled = true;
      resolve(new OutboundTunnelSocket(socket, head));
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
            `WORKER_TUNNEL_UPGRADE_FAILED: HTTP ${res.statusCode ?? 0} ${bodyText}`,
          ),
        );
      });
    });

    req.on("timeout", () => req.destroy(new Error("WORKER_TUNNEL_TIMEOUT")));
    req.on("error", (err) => fail(err instanceof Error ? err : new Error(String(err))));
    req.end();
  });
}

export interface UiRecorderWorkerSessionRunnerOptions {
  readonly tunnelWsUrl: string;
  readonly workerBearerToken: string;
  readonly cdpSession: CdpSessionLike;
  readonly page?: Page;
  readonly viewport?: { readonly width: number; readonly height: number };
  readonly screencastQuality?: number;
  readonly runQuickGuardianOnSeal?: boolean;
  readonly guardianArtifactDir?: string;
  readonly recorderHostOptions?: Partial<FullmagRecorderSessionHostOptions>;
}

/**
 * Mode B NAT-safe outbound recorder tunnel runner (`runner-ui` -> Hub).
 * Connects outbound over WS/WSS with `Bearer fmv_...` (`worker:ui`), drives CDP
 * `Page.startScreencast` (`format: "jpeg", quality: 82`), `Page.screencastFrameAck`,
 * `Input.dispatchMouseEvent` / `Input.dispatchKeyEvent`, and `FullmagRecorderSessionHost`.
 */
export class UiRecorderWorkerSessionRunner {
  private readonly options: UiRecorderWorkerSessionRunnerOptions;
  private readonly viewport: { readonly width: number; readonly height: number };
  private readonly recorderHost: FullmagRecorderSessionHost;
  private tunnel: OutboundTunnelSocket | null = null;
  private detachPlaywright: (() => void) | null = null;
  private screencastListener: ((payload: any) => void) | null = null;
  private keepaliveTimer: ReturnType<typeof setInterval> | null = null;
  private stopped = false;

  constructor(options: UiRecorderWorkerSessionRunnerOptions) {
    this.options = options;
    this.viewport = options.viewport ?? { width: 1440, height: 900 };

    const defaultBridge = options.page
      ? createPlaywrightTrustedClickBridge(options.page)
      : {
          armOneShotTrustedPointerPassthrough: async () => {},
          dispatchTrustedClick: async (x: number, y: number, modifiers: number) => {
            await options.cdpSession.send("Input.dispatchMouseEvent", {
              type: "mousePressed",
              x,
              y,
              modifiers,
              button: "left",
              buttons: 1,
              clickCount: 1,
            });
            await options.cdpSession.send("Input.dispatchMouseEvent", {
              type: "mouseReleased",
              x,
              y,
              modifiers,
              button: "left",
              buttons: 0,
              clickCount: 1,
            });
          },
        };

    const userHostOpts = options.recorderHostOptions ?? {};
    this.recorderHost = new FullmagRecorderSessionHost({
      ...userHostOpts,
      armOneShotTrustedPointerPassthrough:
        userHostOpts.armOneShotTrustedPointerPassthrough ??
        defaultBridge.armOneShotTrustedPointerPassthrough,
      dispatchTrustedClick:
        userHostOpts.dispatchTrustedClick ?? defaultBridge.dispatchTrustedClick,
      syncInjectedAgentConfig:
        userHostOpts.syncInjectedAgentConfig ??
        ("syncInjectedAgentConfig" in defaultBridge
          ? defaultBridge.syncInjectedAgentConfig
          : undefined),
      onWireEvent: (event: RecorderWireEvent) => {
        userHostOpts.onWireEvent?.(event);
        this.forwardHostWireEvent(event);
        if (
          event.type === "stage_sealed" &&
          options.page &&
          options.runQuickGuardianOnSeal !== false &&
          event.stage.guardian_checkpoint !== "none"
        ) {
          void GuardianSuite.run(options.page, {
            mode: "quick",
            stageId: event.stage.stage_id,
            artifactDir: options.guardianArtifactDir ?? os.tmpdir(),
          })
            .then((report) => {
              this.recorderHost.recordGuardianReport(event.stage.stage_id, report);
            })
            .catch(() => {});
        }
      },
    });
  }

  get host(): FullmagRecorderSessionHost {
    return this.recorderHost;
  }

  private forwardHostWireEvent(event: RecorderWireEvent): void {
    if (!this.tunnel?.isOpen) return;
    const fixtures = this.recorderHost.getGeneratedFixtures();
    const hasFixtures = Object.keys(fixtures).length > 0;
    this.tunnel.sendText(
      JSON.stringify({
        ...event,
        ...(hasFixtures ? { fixtures } : {}),
      }),
    );
  }

  async start(): Promise<void> {
    this.stopped = false;
    this.tunnel = await connectWorkerOutboundTunnel(
      this.options.tunnelWsUrl,
      this.options.workerBearerToken,
    );

    if (this.options.page) {
      const handle = await this.recorderHost.attachPlaywrightTarget(this.options.page);
      this.detachPlaywright = handle.detach;
    }

    this.tunnel.onText((rawText) => {
      void this.handleTunnelMessage(rawText);
    });

    this.screencastListener = (payload: {
      readonly data?: string;
      readonly sessionId?: number;
      readonly metadata?: Record<string, unknown>;
    }) => {
      if (typeof payload?.sessionId === "number") {
        void this.options.cdpSession
          .send("Page.screencastFrameAck", { sessionId: payload.sessionId })
          .catch(() => {});
      }
      if (!this.stopped && this.tunnel?.isOpen && typeof payload?.data === "string") {
        this.tunnel.sendText(
          JSON.stringify({
            type: "screencast_frame",
            format: "jpeg",
            data: payload.data,
            metadata: payload.metadata ?? {},
          }),
        );
      }
    };

    this.options.cdpSession.on("Page.screencastFrame", this.screencastListener);
    await this.options.cdpSession.send("Page.startScreencast", {
      format: "jpeg",
      quality: this.options.screencastQuality ?? 82,
      maxWidth: this.viewport.width,
      maxHeight: this.viewport.height,
      everyNthFrame: 1,
    });

    // Send initial snapshot over tunnel immediately so attached browser rail hydrates
    this.forwardHostWireEvent({
      type: "session_snapshot",
      snapshot: this.recorderHost.getSnapshot(),
    });

    this.keepaliveTimer = setInterval(() => {
      this.tunnel?.ping();
    }, 25_000);
    this.keepaliveTimer.unref();
  }

  private async handleTunnelMessage(rawText: string): Promise<void> {
    let parsed: Record<string, unknown>;
    try {
      parsed = JSON.parse(rawText) as Record<string, unknown>;
    } catch {
      return;
    }

    try {
      if (parsed.type === "cdp_input" && parsed.event && typeof parsed.event === "object") {
        await dispatchRemoteInputToCdp(
          this.options.cdpSession,
          parsed.event as RemoteCdpInputEvent,
          this.viewport,
        );
        return;
      }

      if (
        parsed.type === "recorder_command" &&
        parsed.command &&
        typeof parsed.command === "object"
      ) {
        await this.recorderHost.handleWireCommand(parsed.command as RecorderWireCommand);
        const fixtures = this.recorderHost.getGeneratedFixtures();
        if (Object.keys(fixtures).length > 0 && this.tunnel?.isOpen) {
          this.tunnel.sendText(JSON.stringify({ type: "draft_fixtures_sync", fixtures }));
        }
        return;
      }
    } catch (err) {
      if (this.tunnel?.isOpen) {
        this.tunnel.sendText(
          JSON.stringify({
            type: "recorder_error",
            code: "WORKER_COMMAND_FAILED",
            message: err instanceof Error ? err.message : String(err),
          }),
        );
      }
    }
  }

  async stop(): Promise<void> {
    if (this.stopped) return;
    this.stopped = true;
    if (this.keepaliveTimer) {
      clearInterval(this.keepaliveTimer);
      this.keepaliveTimer = null;
    }
    if (this.screencastListener && this.options.cdpSession.off) {
      this.options.cdpSession.off("Page.screencastFrame", this.screencastListener);
    }
    this.screencastListener = null;
    await this.options.cdpSession.send("Page.stopScreencast", {}).catch(() => {});
    this.detachPlaywright?.();
    this.detachPlaywright = null;
    this.tunnel?.close(1000);
    this.tunnel = null;
  }
}

export interface ClaimedRecorderWorkerAssignment {
  readonly claimed: boolean;
  readonly session: UiRecorderSessionRecord | null;
  readonly target_url: string | null;
  readonly tunnel_ws_path: string | null;
}

export async function claimNextUiRecorderSessionFromHub(options: {
  readonly hubBaseUrl: string;
  readonly workerBearerToken: string;
  readonly workerId: string;
  readonly nodeId?: string | null;
  readonly fetchImpl?: typeof fetch;
}): Promise<ClaimedRecorderWorkerAssignment> {
  const fetchFn = options.fetchImpl ?? globalThis.fetch;
  const base = options.hubBaseUrl.replace(/\/+$/, "");
  const res = await fetchFn(`${base}/api/workers/ui-recorder/claim`, {
    method: "POST",
    headers: {
      Accept: "application/json",
      "Content-Type": "application/json",
      Authorization: `Bearer ${options.workerBearerToken}`,
    },
    body: JSON.stringify({
      worker_id: options.workerId,
      ...(options.nodeId ? { node_id: options.nodeId } : {}),
    }),
  });
  if (!res.ok) {
    throw new Error(`RECORDER_CLAIM_HTTP_${res.status}: ${await res.text()}`);
  }
  return (await res.json()) as ClaimedRecorderWorkerAssignment;
}

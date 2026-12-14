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
import { buildWebGlChromiumArgs } from "./readiness.js";

const RFC6455_GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
export const WORKER_TUNNEL_MAX_WS_PAYLOAD_BYTES = 96 * 1024 * 1024; // 96 MiB for <= 64 MiB binary .fms Base64 sync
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

const SPECIAL_VIRTUAL_KEY_CODES: Readonly<Record<string, number>> = {
  Backspace: 8,
  Tab: 9,
  Enter: 13,
  Shift: 16,
  ShiftLeft: 16,
  ShiftRight: 16,
  Control: 17,
  ControlLeft: 17,
  ControlRight: 17,
  Alt: 18,
  AltLeft: 18,
  AltRight: 18,
  Escape: 27,
  " ": 32,
  Space: 32,
  PageUp: 33,
  PageDown: 34,
  End: 35,
  Home: 36,
  ArrowLeft: 37,
  ArrowUp: 38,
  ArrowRight: 39,
  ArrowDown: 40,
  Insert: 45,
  Delete: 46,
  Meta: 91,
  MetaLeft: 91,
  MetaRight: 92,
};

export function resolveCdpVirtualKeyCode(event: {
  readonly key: string;
  readonly code?: string;
  readonly windowsVirtualKeyCode?: number;
}): number | undefined {
  if (typeof event.windowsVirtualKeyCode === "number" && event.windowsVirtualKeyCode > 0) {
    return event.windowsVirtualKeyCode;
  }
  const byKey = SPECIAL_VIRTUAL_KEY_CODES[event.key];
  if (typeof byKey === "number") return byKey;
  if (event.code) {
    const byCode = SPECIAL_VIRTUAL_KEY_CODES[event.code];
    if (typeof byCode === "number") return byCode;
    if (/^Key[A-Z]$/.test(event.code)) {
      return event.code.charCodeAt(3);
    }
    if (/^Digit[0-9]$/.test(event.code)) {
      return event.code.charCodeAt(5);
    }
    const fnMatch = event.code.match(/^F([1-9]|1[0-2])$/);
    if (fnMatch) {
      return 111 + Number(fnMatch[1]);
    }
  }
  if (event.key.length === 1) {
    const upper = event.key.toUpperCase();
    const ch = upper.charCodeAt(0);
    if ((ch >= 65 && ch <= 90) || (ch >= 48 && ch <= 57)) {
      return ch;
    }
  }
  return undefined;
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
      const vk = resolveCdpVirtualKeyCode(event);
      await cdp.send("Input.dispatchKeyEvent", {
        type: event.kind === "keyup" ? "keyUp" : text ? "keyDown" : "rawKeyDown",
        modifiers,
        key: event.key,
        ...(event.code ? { code: event.code } : {}),
        ...(text ? { text, unmodifiedText: text } : {}),
        ...(typeof vk === "number"
          ? {
              windowsVirtualKeyCode: vk,
              nativeVirtualKeyCode: vk,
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

  constructor(socket: Duplex, head?: Buffer, maxPayloadBytes = WORKER_TUNNEL_MAX_WS_PAYLOAD_BYTES) {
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
  private readonly syncedFixtureDigests = new Map<string, string>();
  private readonly closedWaiters = new Set<() => void>();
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

  private syncChangedFixturesToHub(): void {
    if (!this.tunnel?.isOpen) return;
    const allFixtures = this.recorderHost.getGeneratedFixtures();
    const changed: Record<string, string> = {};
    let changedCount = 0;
    for (const [relPath, content] of Object.entries(allFixtures)) {
      const digest = `${content.length}:${createHash("sha256").update(content, "utf8").digest("hex")}`;
      if (this.syncedFixtureDigests.get(relPath) !== digest) {
        this.syncedFixtureDigests.set(relPath, digest);
        changed[relPath] = content;
        changedCount += 1;
      }
    }
    if (changedCount > 0 && this.tunnel.isOpen) {
      this.tunnel.sendText(JSON.stringify({ type: "draft_fixtures_sync", fixtures: changed }));
    }
  }

  private forwardHostWireEvent(event: RecorderWireEvent): void {
    if (!this.tunnel?.isOpen) return;
    this.syncChangedFixturesToHub();
    this.tunnel.sendText(JSON.stringify(event));
  }

  waitUntilClosed(): Promise<void> {
    if (this.stopped || !this.tunnel?.isOpen) {
      return Promise.resolve();
    }
    return new Promise((resolve) => {
      this.closedWaiters.add(resolve);
    });
  }

  private notifyClosedWaiters(): void {
    for (const resolve of [...this.closedWaiters]) {
      this.closedWaiters.delete(resolve);
      resolve();
    }
  }

  async start(): Promise<void> {
    this.stopped = false;
    this.tunnel = await connectWorkerOutboundTunnel(
      this.options.tunnelWsUrl,
      this.options.workerBearerToken,
    );
    this.tunnel.onClose(() => {
      this.notifyClosedWaiters();
    });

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
        this.syncChangedFixturesToHub();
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
    this.notifyClosedWaiters();
  }
}

/**
 * Shared single-browser mutex coordinating batch `WorkerRunnerLoop` UI runs and
 * interactive Mode B `UiRecorderWorkerLoop` sessions on the same `runner-ui` process.
 */
export class UiWorkerBrowserMutex {
  private locked = false;
  private readonly queue: Array<() => void> = [];

  get isBusy(): boolean {
    return this.locked;
  }

  tryAcquire(): (() => void) | null {
    if (this.locked) return null;
    this.locked = true;
    let released = false;
    return () => {
      if (released) return;
      released = true;
      this.releaseNext();
    };
  }

  async acquire(): Promise<() => void> {
    const immediate = this.tryAcquire();
    if (immediate) return immediate;
    await new Promise<void>((resolve) => {
      this.queue.push(resolve);
    });
    let released = false;
    return () => {
      if (released) return;
      released = true;
      this.releaseNext();
    };
  }

  private releaseNext(): void {
    const next = this.queue.shift();
    if (next) {
      next();
    } else {
      this.locked = false;
    }
  }
}

export interface OpenedRecorderBrowserTarget {
  readonly page?: Page;
  readonly cdpSession: CdpSessionLike;
  readonly viewport: { readonly width: number; readonly height: number };
  readonly recorderHostOptions?: Partial<FullmagRecorderSessionHostOptions>;
  close(): Promise<void>;
}

export interface UiRecorderWorkerLoopOptions {
  readonly baseUrl: string;
  readonly workerId: string;
  readonly workerToken?: string;
  readonly nodeId?: string | null;
  readonly pollIntervalMs?: number;
  readonly overrideTargetUrl?: string;
  readonly browserMutex?: UiWorkerBrowserMutex;
  readonly fetchImpl?: typeof fetch;
  readonly browserSessionFactory?: (
    session: UiRecorderSessionRecord,
    targetUrl: string,
  ) => Promise<OpenedRecorderBrowserTarget>;
  readonly logger?: (entry: Record<string, unknown>) => void;
}

function parseViewportSpec(spec?: string | null): { readonly width: number; readonly height: number } {
  if (typeof spec === "string") {
    const match = spec.trim().match(/^(\d{3,5})x(\d{3,5})(?:@\d+)?$/i);
    if (match) {
      return { width: Number(match[1]), height: Number(match[2]) };
    }
  }
  return { width: 1440, height: 900 };
}

function toHubWebSocketBaseUrl(httpBaseUrl: string): string {
  const clean = httpBaseUrl.replace(/\/+$/, "");
  if (clean.startsWith("https://")) {
    return `wss://${clean.slice("https://".length)}`;
  }
  if (clean.startsWith("http://")) {
    return `ws://${clean.slice("http://".length)}`;
  }
  return clean;
}

async function defaultOpenPlaywrightRecorderBrowserTarget(
  session: UiRecorderSessionRecord,
  targetUrl: string,
): Promise<OpenedRecorderBrowserTarget> {
  const { chromium } = await import("@playwright/test");
  const viewport = parseViewportSpec(session.viewport_spec);
  const args = buildWebGlChromiumArgs(session.webgl_profile ?? "swiftshader");
  const browser = await chromium.launch({
    headless: true,
    args,
  });
  try {
    const context = await browser.newContext({ viewport });
    const page = await context.newPage();
    await page.goto(targetUrl, { waitUntil: "domcontentloaded", timeout: 45_000 }).catch(() => {});
    const cdpSession = (await context.newCDPSession(page)) as unknown as CdpSessionLike;
    return {
      page,
      cdpSession,
      viewport,
      recorderHostOptions: {
        apiBaseUrl: (session.backend_api_url ?? targetUrl).replace(/\/+$/, ""),
      },
      async close() {
        await cdpSession.detach?.().catch(() => {});
        await context.close().catch(() => {});
        await browser.close().catch(() => {});
      },
    };
  } catch (err) {
    await browser.close().catch(() => {});
    throw err;
  }
}

export class UiRecorderWorkerLoop {
  private readonly options: UiRecorderWorkerLoopOptions;
  private readonly log: (entry: Record<string, unknown>) => void;
  private stopRequested = false;
  private wakeWaiter: (() => void) | null = null;
  private activeRunner: UiRecorderWorkerSessionRunner | null = null;

  constructor(options: UiRecorderWorkerLoopOptions) {
    this.options = options;
    this.log = options.logger ?? ((entry) => console.log(JSON.stringify(entry)));
  }

  private get effectiveNodeId(): string {
    return (
      this.options.nodeId?.trim() ||
      process.env.FULLMAGVALID_NODE_ID?.trim() ||
      os.hostname()
    );
  }

  private waitForNextPoll(pollMs: number): Promise<void> {
    return new Promise((resolve) => {
      if (this.stopRequested) {
        resolve();
        return;
      }
      let settled = false;
      const done = () => {
        if (settled) return;
        settled = true;
        clearTimeout(timer);
        if (this.wakeWaiter === done) {
          this.wakeWaiter = null;
        }
        resolve();
      };
      const timer = setTimeout(done, pollMs);
      this.wakeWaiter = done;
    });
  }

  async start(): Promise<void> {
    this.stopRequested = false;
    const pollMs = Math.max(40, this.options.pollIntervalMs ?? 1200);
    const token = this.options.workerToken?.trim() ?? "";

    if (!token) {
      this.log({
        event: "testlab.ui_recorder_worker.disabled_no_token",
        workerId: this.options.workerId,
      });
      while (!this.stopRequested) {
        await this.waitForNextPoll(Math.max(1000, pollMs));
      }
      return;
    }

    const factory =
      this.options.browserSessionFactory ?? defaultOpenPlaywrightRecorderBrowserTarget;
    const wsBase = toHubWebSocketBaseUrl(this.options.baseUrl);

    while (!this.stopRequested) {
      if (this.options.browserMutex?.isBusy) {
        await this.waitForNextPoll(pollMs);
        continue;
      }

      let releaseMutex: (() => void) | null = null;
      let claimedSession: UiRecorderSessionRecord | null = null;
      let openedTarget: OpenedRecorderBrowserTarget | null = null;
      let runner: UiRecorderWorkerSessionRunner | null = null;

      try {
        const claimed = await claimNextUiRecorderSessionFromHub({
          hubBaseUrl: this.options.baseUrl,
          workerBearerToken: token,
          workerId: this.options.workerId,
          nodeId: this.effectiveNodeId,
          fetchImpl: this.options.fetchImpl,
        });

        if (!claimed.claimed || !claimed.session || !claimed.tunnel_ws_path) {
          await this.waitForNextPoll(pollMs);
          continue;
        }

        claimedSession = {
          ...claimed.session,
          ...(claimed.backend_api_url && !claimed.session.backend_api_url
            ? { backend_api_url: claimed.backend_api_url }
            : {}),
          ...(claimed.target_url && !claimed.session.target_url
            ? { target_url: claimed.target_url }
            : {}),
        };
        releaseMutex = this.options.browserMutex
          ? await this.options.browserMutex.acquire()
          : () => {};

        const targetUrl = (
          this.options.overrideTargetUrl ??
          process.env.TESTLAB_UI_TARGET_URL ??
          claimed.target_url ??
          "http://target-app.internal:8080"
        ).replace(/\/+$/, "");

        this.log({
          event: "testlab.ui_recorder_worker.session_claimed",
          workerId: this.options.workerId,
          recorderSessionId: claimedSession.recorder_session_id,
          webglProfile: claimedSession.webgl_profile,
          targetUrl,
        });

        openedTarget = await factory(claimedSession, targetUrl);
        runner = new UiRecorderWorkerSessionRunner({
          tunnelWsUrl: `${wsBase}${claimed.tunnel_ws_path}`,
          workerBearerToken: token,
          cdpSession: openedTarget.cdpSession,
          page: openedTarget.page,
          viewport: openedTarget.viewport,
          recorderHostOptions: openedTarget.recorderHostOptions,
        });
        this.activeRunner = runner;

        await runner.start();
        if (!this.stopRequested) {
          await runner.waitUntilClosed();
        }
      } catch (err) {
        this.log({
          event: "testlab.ui_recorder_worker.error",
          workerId: this.options.workerId,
          recorderSessionId: claimedSession?.recorder_session_id ?? null,
          message: err instanceof Error ? err.message : String(err),
        });
        if (!claimedSession) {
          await this.waitForNextPoll(pollMs);
          continue;
        }
      } finally {
        if (this.activeRunner === runner) {
          this.activeRunner = null;
        }
        if (runner) {
          await runner.stop().catch(() => {});
        }
        if (openedTarget) {
          await openedTarget.close().catch(() => {});
        }
        releaseMutex?.();
      }
    }
  }

  stop(): void {
    this.stopRequested = true;
    if (this.activeRunner) {
      void this.activeRunner.stop().catch(() => {});
    }
    this.wakeWaiter?.();
  }
}

export function createUiRecorderWorkerLoop(
  options: UiRecorderWorkerLoopOptions,
): UiRecorderWorkerLoop {
  return new UiRecorderWorkerLoop(options);
}

export interface ClaimedRecorderWorkerAssignment {
  readonly claimed: boolean;
  readonly session: UiRecorderSessionRecord | null;
  readonly target_url: string | null;
  readonly backend_api_url?: string | null;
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

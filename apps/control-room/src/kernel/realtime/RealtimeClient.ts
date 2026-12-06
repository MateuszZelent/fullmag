import type { RequestDiagnosticsController } from "../api/RequestDiagnosticsController";
import { isApiInstanceId } from "../api/apiInstancePin";
import type { KernelEventMap } from "../events/eventTypes";

import {
  realtimeReconnectDelayMs,
  updateRealtimeCommunicationPolicy,
} from "./communicationPolicy";

export interface RealtimeWebSocketLike {
  addEventListener(type: string, listener: (event: MessageEventLike) => void): void;
  close(): void;
  removeEventListener(type: string, listener: (event: MessageEventLike) => void): void;
}

const FULLMAG_LIVE_SUBPROTOCOL = "fullmag.live.v1";

interface MessageEventLike {
  data: string;
}

interface RealtimeBridge {
  handleEvent(event: Record<string, unknown>, requestScopeEpoch?: string | null): boolean;
}

interface RealtimeClientOptions {
  authToken?: string | null;
  /**
   * Optional async token resolver invoked before opening a socket when no
   * static `authToken` is configured (e.g. local Tauri desktop window bridge
   * exact-origin capability).
   */
  resolveAuthToken?: () => Promise<string | null>;
  beforeConnect?: () => Promise<boolean>;
  bridge: RealtimeBridge;
  createSocket?: (url: string, protocol: string, ...extraProtocols: string[]) => RealtimeWebSocketLike;
  diagnostics?: RequestDiagnosticsController;
  expectedRequestScopeEpoch?: string | null;
  expectedSessionId?: string | null;
  expectedApiInstance?: string | null;
  /** Called after an already-established socket connects again. */
  onReconnected?: () => void;
  onScopeMismatch?: () => void;
  onStatusChange?: (status: RealtimeConnectionStatus) => void;
  sessionScopeKey?: string | null;
  scheduleReconnect?: (callback: () => void, delayMs: number) => () => void;
  url: string;
}

export type RealtimeConnectionStatus =
  KernelEventMap["session:status-changed"]["status"];

export class RealtimeClient {
  private connectionGeneration = 0;
  private validatingConnection = false;
  private closedByClient = false;
  private hasConnected = false;
  private lastSeenSeq: number | null = null;
  private reconnectAttempts = 0;
  private reconnectCancel: (() => void) | null = null;
  private scopeAccepted = false;
  private socket: RealtimeWebSocketLike | null = null;
  private readonly handleClose = () => {
    const socket = this.socket;
    if (socket) {
      socket.removeEventListener("message", this.handleMessage);
      socket.removeEventListener("open", this.handleOpen);
      socket.removeEventListener("close", this.handleClose);
    }
    this.socket = null;
    if (!this.closedByClient) {
      this.notifyStatus("disconnected");
      this.scheduleReconnect();
    }
  };
  private readonly handleOpen = () => {
    const reconnected = this.hasConnected;
    this.hasConnected = true;
    this.reconnectAttempts = 0;
    this.notifyStatus("connected");
    if (reconnected) {
      this.options.onReconnected?.();
    }
  };
  private readonly handleMessage = (event: MessageEventLike) => {
    const byteLength = byteLengthFromText(event.data);
    try {
      const parsed = JSON.parse(event.data) as Record<string, unknown>;
      if (
        this.options.expectedSessionId &&
        parsed.session_id !== this.options.expectedSessionId
      ) {
        this.options.onScopeMismatch?.();
        this.close();
        return;
      }
      if (this.options.expectedRequestScopeEpoch) {
        if (parsed.type === "hello") {
          const payload =
            parsed.payload && typeof parsed.payload === "object"
              ? (parsed.payload as Record<string, unknown>)
              : null;
          if (
            payload?.request_scope_epoch !==
            this.options.expectedRequestScopeEpoch
          ) {
            this.options.onScopeMismatch?.();
            this.close();
            return;
          }
          this.scopeAccepted = true;
        } else if (!this.scopeAccepted) {
          return;
        }
      }
      this.options.diagnostics?.record({
        byteLength,
        channel: "websocket",
        detail: realtimeDiagnosticDetail(parsed),
        direction: "rx",
        durationMs: null,
        messageType:
          typeof parsed.type === "string" ? parsed.type : "unknown-message",
        method: "WS",
        outcome: "ok",
        path: pathFromUrl(this.options.url),
        requestId: "websocket",
        status: null,
      });
      updateRealtimePolicyFromEvent(parsed);
      if (this.options.expectedRequestScopeEpoch) {
        this.bridge.handleEvent(parsed, this.options.expectedRequestScopeEpoch);
      } else {
        this.bridge.handleEvent(parsed);
      }
      this.recordSequence(parsed);
    } catch {
      this.options.diagnostics?.record({
        byteLength,
        channel: "websocket",
        detail: "invalid json",
        direction: "rx",
        durationMs: null,
        messageType: "invalid-json",
        method: "WS",
        outcome: "error",
        sessionScopeKey: this.options.sessionScopeKey,
        path: pathFromUrl(this.options.url),
        requestId: "websocket",
        status: null,
      });
      return;
    }
  };

  constructor(private readonly options: RealtimeClientOptions) {}

  private get bridge(): RealtimeBridge {
    return this.options.bridge;
  }

  connect(): void {
    if (this.socket || this.validatingConnection) {
      return;
    }
    this.closedByClient = false;
    this.reconnectCancel?.();
    this.reconnectCancel = null;
    this.scopeAccepted = false;
    this.notifyStatus("connecting");

    const generation = ++this.connectionGeneration;
    if (this.options.beforeConnect || this.options.resolveAuthToken) {
      this.validatingConnection = true;
      void Promise.resolve()
        .then(async () => {
          if (this.options.beforeConnect) {
            const allowed = await this.options.beforeConnect();
            if (generation !== this.connectionGeneration || this.closedByClient) {
              return { status: "aborted" as const };
            }
            if (!allowed) {
              return { status: "rejected" as const };
            }
          }
          const resolvedToken = this.options.authToken?.trim()
            ? this.options.authToken
            : this.options.resolveAuthToken
              ? await this.options.resolveAuthToken()
              : null;
          if (generation !== this.connectionGeneration || this.closedByClient) {
            return { status: "aborted" as const };
          }
          return { status: "ready" as const, token: resolvedToken };
        })
        .then((outcome) => {
          if (
            outcome.status === "aborted" ||
            generation !== this.connectionGeneration ||
            this.closedByClient
          ) {
            return;
          }
          this.validatingConnection = false;
          if (outcome.status === "rejected") {
            this.close();
            this.notifyStatus("disconnected");
            this.options.onScopeMismatch?.();
            return;
          }
          this.openSocket(outcome.token);
        })
        .catch(() => {
          if (generation !== this.connectionGeneration || this.closedByClient) return;
          this.validatingConnection = false;
          this.notifyStatus("disconnected");
          this.scheduleReconnect();
        });
      return;
    }
    this.openSocket(this.options.authToken ?? null);
  }

  private openSocket(resolvedAuthToken?: string | null): void {
    const url = this.connectionUrl();
    const pin = this.options.expectedApiInstance;
    if (pin && !isApiInstanceId(pin)) {
      this.close();
      this.options.onScopeMismatch?.();
      return;
    }
    const instanceProtocol = pin ? `fullmag.api-instance.${pin}` : undefined;
    const authToken = (resolvedAuthToken ?? this.options.authToken)?.trim();
    const authProtocol = authToken
      ? `fullmag.auth.b64.${toBase64UrlNoPad(authToken)}`
      : undefined;
    const extraProtocols = [instanceProtocol, authProtocol].filter(
      (protocol): protocol is string => Boolean(protocol),
    );
    const socket = this.options.createSocket
      ? extraProtocols.length > 0
        ? this.options.createSocket(url, FULLMAG_LIVE_SUBPROTOCOL, ...extraProtocols)
        : this.options.createSocket(url, FULLMAG_LIVE_SUBPROTOCOL)
      : new WebSocket(
          url,
          extraProtocols.length > 0
            ? [FULLMAG_LIVE_SUBPROTOCOL, ...extraProtocols]
            : FULLMAG_LIVE_SUBPROTOCOL,
        );
    this.options.diagnostics?.record({
      byteLength: byteLengthFromText(FULLMAG_LIVE_SUBPROTOCOL),
      channel: "websocket",
      detail: "connect",
      direction: "tx",
      durationMs: null,
      messageType: FULLMAG_LIVE_SUBPROTOCOL,
      method: "WS",
      outcome: "sent",
      path: pathFromUrl(url),
      requestId: "websocket",
      status: null,
    });
    socket.addEventListener("message", this.handleMessage);
    socket.addEventListener("open", this.handleOpen);
    socket.addEventListener("close", this.handleClose);
    this.socket = socket;
  }

  close(): void {
    this.connectionGeneration++;
    this.validatingConnection = false;
    this.closedByClient = true;
    this.hasConnected = false;
    this.reconnectAttempts = 0;
    this.reconnectCancel?.();
    this.reconnectCancel = null;
    this.scopeAccepted = false;
    if (!this.socket) {
      this.notifyStatus("idle");
      return;
    }

    this.socket.removeEventListener("message", this.handleMessage);
    this.socket.removeEventListener("open", this.handleOpen);
    this.socket.removeEventListener("close", this.handleClose);
    this.socket.close();
    this.socket = null;
    this.notifyStatus("idle");
  }

  private notifyStatus(status: RealtimeConnectionStatus): void {
    this.options.onStatusChange?.(status);
  }

  private scheduleReconnect(): void {
    if (this.reconnectCancel) return;
    const baseDelay = realtimeReconnectDelayMs();
    const attempt = this.reconnectAttempts;
    this.reconnectAttempts = Math.min(this.reconnectAttempts + 1, 6);
    const delayMs =
      attempt === 0
        ? baseDelay
        : Math.round(
            Math.min(baseDelay * Math.pow(2, attempt), 30_000) *
              (0.85 + 0.3 * Math.random()),
          );
    const schedule =
      this.options.scheduleReconnect ??
      ((callback: () => void, delayMs: number) => {
        const timeoutId = setTimeout(callback, delayMs);
        return () => clearTimeout(timeoutId);
      });
    this.reconnectCancel = schedule(() => {
      this.reconnectCancel = null;
      if (!this.closedByClient) {
        this.connect();
      }
    }, delayMs);
  }

  private connectionUrl(): string {
    if (this.lastSeenSeq === null) {
      return this.options.url;
    }

    try {
      const url = new URL(this.options.url);
      url.searchParams.set("after_seq", String(this.lastSeenSeq));
      return url.toString();
    } catch {
      const separator = this.options.url.includes("?") ? "&" : "?";
      return `${this.options.url}${separator}after_seq=${this.lastSeenSeq}`;
    }
  }

  private recordSequence(event: Record<string, unknown>): void {
    const seq = event.seq;
    if (typeof seq !== "number" || !Number.isSafeInteger(seq) || seq < 0) {
      return;
    }

    this.lastSeenSeq = Math.max(this.lastSeenSeq ?? 0, seq);
  }
}

function updateRealtimePolicyFromEvent(event: Record<string, unknown>): void {
  if (event.type !== "hello") return;
  const payload =
    event.payload && typeof event.payload === "object"
      ? (event.payload as Record<string, unknown>)
      : null;
  updateRealtimeCommunicationPolicy(payload?.communication_policy);
}

function realtimeDiagnosticDetail(event: Record<string, unknown>): string {
  if (event.type !== "resource.batch_changed") {
    return "message";
  }
  const payload =
    event.payload && typeof event.payload === "object"
      ? (event.payload as Record<string, unknown>)
      : null;
  const changes = Array.isArray(payload?.changes) ? payload.changes : [];
  const changeSummary = changes
    .slice(0, 6)
    .map((change) => {
      if (!change || typeof change !== "object") return "unknown";
      const record = change as Record<string, unknown>;
      const resource = typeof record.resource === "string" ? record.resource : "?";
      const resourceId =
        typeof record.resource_id === "string" ? `:${record.resource_id}` : "";
      const revision =
        typeof record.revision === "number" || typeof record.revision === "string"
          ? `@${record.revision}`
          : "";
      const quantityIds = Array.isArray(record.quantity_ids)
        ? record.quantity_ids
            .filter((value): value is string => typeof value === "string")
            .join(",")
        : "";
      const quantitySuffix = quantityIds ? `[${quantityIds}]` : "";
      const fetch =
        typeof record.recommended_fetch === "string"
          ? `->${record.recommended_fetch}`
          : "";
      const broad = record.broad === true ? ":broad" : "";
      return `${resource}${resourceId}${quantitySuffix}${broad}${revision}${fetch}`;
    })
    .join(" ");
  const truncated = changes.length > 6 ? ` +${changes.length - 6}` : "";
  const coalesced = payload?.coalesced === true ? "coalesced" : "immediate";
  const windowMs =
    typeof payload?.window_ms === "number" ? ` window=${payload.window_ms}ms` : "";
  const seq =
    typeof event.seq === "number" || typeof event.seq === "string"
      ? ` seq=${event.seq}`
      : "";
  return `${coalesced}${windowMs}${seq} changes=${changeSummary}${truncated}`.trim();
}

export function toBase64UrlNoPad(value: string): string {
  const bytes = new TextEncoder().encode(value);
  let binary = "";
  for (let index = 0; index < bytes.length; index += 1) {
    binary += String.fromCharCode(bytes[index]);
  }
  return btoa(binary).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/g, "");
}

function byteLengthFromText(value: string): number {
  return new TextEncoder().encode(value).byteLength;
}

function pathFromUrl(url: string): string {
  try {
    return new URL(url).pathname;
  } catch {
    return url;
  }
}

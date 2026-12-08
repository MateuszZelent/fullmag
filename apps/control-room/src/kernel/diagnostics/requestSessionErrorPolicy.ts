import {
  DIAGNOSTICS_SESSION_ERRORS_PATH,
  PLATFORM_INSTANCES_PATH,
} from "../api/apiPaths";
import { canonicalizeApiDiagnosticPath } from "../api/apiRuntimeTarget";
import type { SessionErrorOccurrence } from "../api/apiTypes";
import {
  isRequestDiagnosticFailure,
  type RequestDiagnosticEntry,
} from "../api/RequestDiagnosticsController";
import type { SessionErrorInput } from "./sessionErrorStore";

const BARE_ATTEMPT_DETAIL_PATTERN = /^attempt \d+$/i;
const TRANSIENT_DISCOVERY_HTTP_STATUSES = new Set([0, 502, 503, 504]);
const TRANSIENT_DISCOVERY_ERROR_CODES = new Set([
  "HTTP_0",
  "HTTP_502",
  "HTTP_503",
  "HTTP_504",
  "NETWORK_ERROR",
]);

function isTransientPlatformDiscoveryFailure(
  diagnosticPath: string,
  entry: RequestDiagnosticEntry,
): boolean {
  if (diagnosticPath !== PLATFORM_INSTANCES_PATH) return false;
  if (entry.outcome === "network-error") return true;
  return (
    entry.status !== null && TRANSIENT_DISCOVERY_HTTP_STATUSES.has(entry.status)
  );
}

export function isTransientPlatformDiscoveryRecovery(
  entry: RequestDiagnosticEntry,
): boolean {
  return (
    entry.direction === "rx" &&
    entry.outcome === "ok" &&
    canonicalizeApiDiagnosticPath(entry.path) === PLATFORM_INSTANCES_PATH
  );
}

export function isTransientPlatformDiscoverySessionError(
  event: Pick<SessionErrorOccurrence, "category" | "code" | "path">,
): boolean {
  if (event.category !== "api" || !event.path || !event.code) return false;
  if (!TRANSIENT_DISCOVERY_ERROR_CODES.has(event.code)) return false;
  const rawPath = event.path.trim().replace(/^[A-Z]+\s+/, "");
  return canonicalizeApiDiagnosticPath(rawPath) === PLATFORM_INSTANCES_PATH;
}

export function buildRequestSessionErrorInput(
  entry: RequestDiagnosticEntry,
): SessionErrorInput | null {
  const diagnosticPath = canonicalizeApiDiagnosticPath(entry.path);
  if (diagnosticPath === DIAGNOSTICS_SESSION_ERRORS_PATH) return null;
  if (!isRequestDiagnosticFailure(entry)) return null;
  if (isTransientPlatformDiscoveryFailure(diagnosticPath, entry)) return null;

  const statusLabel =
    entry.status !== null ? `HTTP ${entry.status}` : entry.outcome;
  const trimmedDetail = entry.detail?.trim() ?? "";
  const message =
    trimmedDetail && !BARE_ATTEMPT_DETAIL_PATTERN.test(trimmedDetail)
      ? trimmedDetail
      : `${entry.method} ${entry.path} failed (${statusLabel}).`;

  return {
    category: "api",
    code:
      entry.status !== null
        ? `HTTP_${entry.status}`
        : entry.channel === "websocket"
          ? "WS_ERROR"
          : "NETWORK_ERROR",
    detail: [
      `Channel: ${entry.channel}`,
      `Method: ${entry.method}`,
      `Path: ${entry.path}`,
      entry.status !== null ? `Status: ${entry.status}` : null,
      entry.durationMs !== null
        ? `Duration: ${Math.round(entry.durationMs)} ms`
        : null,
      entry.detail ? `Detail: ${entry.detail}` : null,
    ]
      .filter(Boolean)
      .join("\n"),
    message,
    path: `${entry.method} ${entry.path}`,
    requestId: entry.requestId,
    severity: "error",
    source: entry.channel === "websocket" ? "websocket" : "http",
    timestampMs: entry.timestampMs,
    title: `${entry.channel === "websocket" ? "WebSocket" : "API"} ${statusLabel}`,
  };
}

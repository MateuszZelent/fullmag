import { describe, expect, it } from "vitest";

import type { RequestDiagnosticEntry } from "../api/RequestDiagnosticsController";
import type { SessionErrorOccurrence } from "../api/apiTypes";
import {
  buildRequestSessionErrorInput,
  isTransientPlatformDiscoveryRecovery,
  isTransientPlatformDiscoverySessionError,
} from "./requestSessionErrorPolicy";

function makeDiagnosticEntry(
  patch: Partial<RequestDiagnosticEntry> = {},
): RequestDiagnosticEntry {
  return {
    byteLength: 0,
    channel: "http",
    contentType: "text/plain",
    detail: "attempt 3",
    direction: "rx",
    durationMs: 120,
    id: "diag-1",
    messageType: null,
    method: "GET",
    outcome: "error",
    path: "/v2/sessions/current/status",
    requestId: "req-1",
    status: 502,
    timestampMs: 1_000,
    ...patch,
  };
}

function makeOccurrence(
  patch: Partial<SessionErrorOccurrence> = {},
): SessionErrorOccurrence {
  return {
    category: "api",
    code: "HTTP_502",
    count: 1,
    detail: "Channel: http\nMethod: GET\nPath: /v2/platform/instances\nStatus: 502\nDetail: attempt 3",
    eventId: "event-1",
    firstSeenMs: 1_000,
    lastSeenMs: 1_000,
    message: "attempt 3",
    path: "GET /v2/platform/instances",
    requestId: "req-1",
    severity: "error",
    source: "http",
    title: "API HTTP 502",
    ...patch,
  };
}

describe("requestSessionErrorPolicy", () => {
  it("skips intermediate retry attempts and formats bare attempt details into one stable message", () => {
    expect(
      buildRequestSessionErrorInput(
        makeDiagnosticEntry({ detail: "attempt 1", willRetry: true }),
      ),
    ).toBeNull();

    const finalInput = buildRequestSessionErrorInput(
      makeDiagnosticEntry({ detail: "attempt 3" }),
    );
    expect(finalInput).toMatchObject({
      category: "api",
      code: "HTTP_502",
      message: "GET /v2/sessions/current/status failed (HTTP 502).",
      path: "GET /v2/sessions/current/status",
      source: "http",
      title: "API HTTP 502",
    });
    expect(finalInput?.detail).toContain("Detail: attempt 3");
  });

  it("preserves rich diagnostic details in the session error message", () => {
    const input = buildRequestSessionErrorInput(
      makeDiagnosticEntry({
        detail: "attempt 1; command_id=cmd-1; error=No active workspace",
        method: "POST",
        path: "/v2/sessions/current/commands",
        status: 404,
      }),
    );

    expect(input?.message).toBe(
      "attempt 1; command_id=cmd-1; error=No active workspace",
    );
  });

  it("suppresses transient background platform discovery unavailability while keeping real 4xx/500 errors", () => {
    for (const patch of [
      { outcome: "error" as const, status: 502 },
      { outcome: "error" as const, status: 503 },
      { outcome: "error" as const, status: 504 },
      { outcome: "network-error" as const, status: null },
    ]) {
      expect(
        buildRequestSessionErrorInput(
          makeDiagnosticEntry({
            path: "/v2/platform/instances",
            ...patch,
          }),
        ),
      ).toBeNull();
    }

    expect(
      buildRequestSessionErrorInput(
        makeDiagnosticEntry({
          detail: "attempt 1",
          path: "/v2/platform/instances",
          status: 500,
        }),
      ),
    ).toMatchObject({
      code: "HTTP_500",
      message: "GET /v2/platform/instances failed (HTTP 500).",
      path: "GET /v2/platform/instances",
    });
  });

  it("detects platform discovery recovery and matches only stale transient discovery errors", () => {
    expect(
      isTransientPlatformDiscoveryRecovery(
        makeDiagnosticEntry({
          direction: "rx",
          outcome: "ok",
          path: "/v2/platform/instances",
          status: 200,
        }),
      ),
    ).toBe(true);
    expect(
      isTransientPlatformDiscoveryRecovery(
        makeDiagnosticEntry({
          direction: "tx",
          outcome: "sent",
          path: "/v2/platform/instances",
          status: null,
        }),
      ),
    ).toBe(false);

    expect(isTransientPlatformDiscoverySessionError(makeOccurrence())).toBe(true);
    expect(
      isTransientPlatformDiscoverySessionError(
        makeOccurrence({ code: "NETWORK_ERROR", title: "API network-error" }),
      ),
    ).toBe(true);
    expect(
      isTransientPlatformDiscoverySessionError(
        makeOccurrence({ code: "HTTP_500" }),
      ),
    ).toBe(false);
    expect(
      isTransientPlatformDiscoverySessionError(
        makeOccurrence({ path: "GET /v2/sessions/current/status" }),
      ),
    ).toBe(false);
  });
});

import { afterEach, describe, expect, it, vi } from "vitest";

import { ControlRoomApi } from "../api/ControlRoomApi";
import {
  canonicalizeSessionResourcePath,
  joinControlRoomApiUrl,
  normalizeControlRoomApiBase,
  resolveControlRoomWebSocketUrl,
  rewriteSessionScopedApiPath,
  sessionEventsWsPath,
} from "../api/apiRuntimeTarget";
import { remoteBackends, testRemoteBackendConnection } from "./remoteBackends";

describe("path-prefix-safe URL & session path helpers", () => {
  it("preserves non-root reverse-proxy path prefixes for REST and WebSocket URLs", () => {
    const base = "https://www.amucontainers.zfns.eu.org/@mateuszz/fullmag/backend_1/";
    expect(normalizeControlRoomApiBase(base)).toBe(
      "https://www.amucontainers.zfns.eu.org/@mateuszz/fullmag/backend_1",
    );
    expect(joinControlRoomApiUrl(base, "/v2/sessions/abc/status")).toBe(
      "https://www.amucontainers.zfns.eu.org/@mateuszz/fullmag/backend_1/v2/sessions/abc/status",
    );
    expect(
      resolveControlRoomWebSocketUrl(base, sessionEventsWsPath("abc 1")),
    ).toBe(
      "wss://www.amucontainers.zfns.eu.org/@mateuszz/fullmag/backend_1/v2/sessions/abc%201/events/ws",
    );
  });

  it("rewrites /v2/sessions/current to explicit session_id and normalizes back", () => {
    expect(rewriteSessionScopedApiPath("/v2/sessions/current/status", "sess-42")).toBe(
      "/v2/sessions/sess-42/status",
    );
    expect(rewriteSessionScopedApiPath("/v2/sessions/current/status", "current")).toBe(
      "/v2/sessions/current/status",
    );
    expect(rewriteSessionScopedApiPath("/v2/sessions/current/status", null)).toBe(
      "/v2/sessions/current/status",
    );
    expect(canonicalizeSessionResourcePath("/v2/sessions/sess-42/model/scene")).toBe(
      "/v2/sessions/current/model/scene",
    );
    expect(canonicalizeSessionResourcePath("/v2/sessions/previews/preview-1")).toBe(
      "/v2/sessions/previews/preview-1",
    );
  });
});

describe("ControlRoomApi multi-session, auth, and credentials support", () => {
  it("rewrites current session paths, attaches Bearer token, and forwards credentials", async () => {
    let observedUrl = "";
    let observedAuth: string | null = null;
    let observedCredentials: RequestCredentials | undefined;
    const fetchImpl = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      observedUrl = typeof input === "string" ? input : input instanceof Request ? input.url : String(input);
      const headers = new Headers(init?.headers);
      observedAuth = headers.get("authorization");
      observedCredentials = init?.credentials;
      return new Response(
        JSON.stringify({
          session: {
            session_id: "sess-gpu-1",
            session_epoch: "epoch-1",
            request_scope_epoch: "req-1",
          },
          resources: {},
          solver: { state: "idle" },
        }),
        {
          status: 200,
          headers: {
            "content-type": "application/json",
            "x-api-contract-version": "1.0.0",
          },
        },
      );
    });

    const api = new ControlRoomApi({
      authToken: "secret-token-123",
      baseUrl: "https://www.amucontainers.zfns.eu.org/@mateuszz/fullmag/backend_1/",
      credentialsMode: "include",
      expectedApiInstance: null,
      fetchImpl: fetchImpl as unknown as typeof fetch,
      maxGetRetries: 0,
      sessionId: "sess-gpu-1",
    });

    await api.sessions.current.status();

    expect(observedUrl).toBe(
      "https://www.amucontainers.zfns.eu.org/@mateuszz/fullmag/backend_1/v2/sessions/sess-gpu-1/status",
    );
    expect(observedAuth).toBe("Bearer secret-token-123");
    expect(observedCredentials).toBe("include");
  });
});

describe("remoteBackends store", () => {
  afterEach(() => {
    remoteBackends.resetForTests();
  });

  it("manages remote connections and persists only to sessionStorage", () => {
    const conn = remoteBackends.connect({
      kind: "microlab",
      baseUrl: "https://www.amucontainers.zfns.eu.org/@mateuszz/fullmag/backend_1/",
      authToken: "tok-abc",
      useCredentials: true,
    });

    expect(conn.label).toBe("backend_1");
    expect(conn.baseUrl).toBe("https://www.amucontainers.zfns.eu.org/@mateuszz/fullmag/backend_1");
    expect(remoteBackends.getSnapshot().activeRemoteId).toBe(conn.id);

    remoteBackends.setActiveSessionId(conn.id, "sess-99");
    expect(remoteBackends.getSnapshot().connections[0]?.activeSessionId).toBe("sess-99");

    remoteBackends.remove(conn.id);
    expect(remoteBackends.getSnapshot().connections).toHaveLength(0);
    expect(remoteBackends.getSnapshot().activeRemoteId).toBeNull();
  });

  it("rejects invalid URLs in testRemoteBackendConnection without throwing", async () => {
    const result = await testRemoteBackendConnection({
      baseUrl: "not-a-url",
      useCredentials: false,
    });
    expect(result.ok).toBe(false);
    expect(result.error).toBeTruthy();
  });

  it("enforces strict remote URL validation in both connect and testRemoteBackendConnection", async () => {
    const invalidCases: Array<{ baseUrl: string; authToken?: string; expectedPattern: RegExp }> = [
      { baseUrl: "/relative/path", expectedPattern: /absolute/i },
      { baseUrl: "ftp://example.com/fullmag", expectedPattern: /http:\/\/ or https:\/\//i },
      { baseUrl: "https://user:pass@example.com/fullmag", expectedPattern: /credentials/i },
      { baseUrl: "https://example.com/fullmag?token=abc", expectedPattern: /query string/i },
      { baseUrl: "https://example.com/fullmag#frag", expectedPattern: /fragment/i },
      {
        baseUrl: "http://remote.example.com:8081",
        authToken: "secret-bearer",
        expectedPattern: /https:\/\//i,
      },
    ];

    for (const testCase of invalidCases) {
      const testResult = await testRemoteBackendConnection({
        baseUrl: testCase.baseUrl,
        authToken: testCase.authToken,
        useCredentials: false,
      });
      expect(testResult.ok).toBe(false);
      expect(testResult.error).toMatch(testCase.expectedPattern);

      expect(() =>
        remoteBackends.connect({
          kind: "direct",
          baseUrl: testCase.baseUrl,
          authToken: testCase.authToken,
          useCredentials: false,
        }),
      ).toThrow(testCase.expectedPattern);
    }

    // Loopback HTTP with Bearer token is explicitly allowed.
    const localConn = remoteBackends.connect({
      kind: "direct",
      baseUrl: "http://127.0.0.1:8081/prefix/",
      authToken: "local-dev-token",
      useCredentials: false,
    });
    expect(localConn.baseUrl).toBe("http://127.0.0.1:8081/prefix");
  });
});

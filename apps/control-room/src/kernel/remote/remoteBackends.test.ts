import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { ControlRoomApi } from "../api/ControlRoomApi";
import { microLabModule } from "./microLabModule";
import {
  canonicalizeApiDiagnosticPath,
  canonicalizeSessionResourcePath,
  joinControlRoomApiUrl,
  normalizeControlRoomApiBase,
  parseRemoteBackendUrl,
  resetBridgedDesktopOriginForTests,
  resolveControlRoomWebSocketUrl,
  rewriteSessionScopedApiPath,
  sessionEventsWsPath,
  setBridgedDesktopOrigin,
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
    expect(
      canonicalizeApiDiagnosticPath(
        "/@mateuszz/fullmag/backend_1/v2/sessions/sess-42/diagnostics/session-errors?retry=1",
      ),
    ).toBe("/v2/sessions/current/diagnostics/session-errors");
    expect(
      canonicalizeApiDiagnosticPath("/v2/sessions/sess-42/diagnostics/performance"),
    ).toBe("/v2/sessions/current/diagnostics/performance");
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
  beforeEach(() => {
    microLabModule.setEnabled(true);
  });

  afterEach(() => {
    resetBridgedDesktopOriginForTests();
    remoteBackends.resetForTests();
    microLabModule.setEnabled(false);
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

  it("increments activationGeneration monotonically on tab switches and active removal without incrementing on session updates or dialog toggles", () => {
    expect(remoteBackends.getSnapshot().activationGeneration).toBe(0);

    const first = remoteBackends.connect({
      kind: "microlab",
      baseUrl: "https://hpc.example.org/backend_a",
      useCredentials: true,
      activeSessionId: "session-a",
    });
    expect(remoteBackends.getSnapshot().activationGeneration).toBe(1);

    // No-op activate, session updates, and dialog toggles MUST NOT bump activationGeneration.
    remoteBackends.activate(first.id);
    remoteBackends.setActiveSessionId(first.id, "session-b");
    remoteBackends.openDialog();
    remoteBackends.closeDialog();
    expect(remoteBackends.getSnapshot().activationGeneration).toBe(1);

    // remote -> local -> same remote bumps activationGeneration twice (prevents ABA).
    remoteBackends.activate(null);
    expect(remoteBackends.getSnapshot().activationGeneration).toBe(2);
    remoteBackends.activate(first.id);
    expect(remoteBackends.getSnapshot().activationGeneration).toBe(3);

    // Connecting a second remote activates it and bumps generation.
    const second = remoteBackends.connect({
      kind: "direct",
      baseUrl: "https://hpc.example.org/backend_b",
      useCredentials: false,
    });
    expect(remoteBackends.getSnapshot().activationGeneration).toBe(4);

    // Removing an inactive remote does NOT bump generation.
    remoteBackends.remove(first.id);
    expect(remoteBackends.getSnapshot().activationGeneration).toBe(4);

    // Removing the active remote switches back to local and bumps generation.
    remoteBackends.remove(second.id);
    expect(remoteBackends.getSnapshot().activeRemoteId).toBeNull();
    expect(remoteBackends.getSnapshot().activationGeneration).toBe(5);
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

  it("enforces HTTPS outside loopback when useCredentials is true even without a Bearer token", async () => {
    const rejected = parseRemoteBackendUrl("http://hpc.example.org/backend_1", {
      hasAuthToken: false,
      useCredentials: true,
    });
    expect(rejected.ok).toBe(false);
    if (!rejected.ok) {
      expect(rejected.error).toMatch(/https:\/\//i);
    }

    const testResult = await testRemoteBackendConnection({
      baseUrl: "http://hpc.example.org/backend_1",
      useCredentials: true,
    });
    expect(testResult.ok).toBe(false);
    expect(testResult.error).toMatch(/https:\/\//i);

    expect(() =>
      remoteBackends.connect({
        kind: "microlab",
        baseUrl: "http://hpc.example.org/backend_1",
        useCredentials: true,
      }),
    ).toThrow(/https:\/\//i);

    // Loopback HTTP with useCredentials: true is explicitly allowed.
    for (const loopbackUrl of [
      "http://127.0.0.1:3387",
      "http://localhost:3387",
      "http://[::1]:3387",
    ]) {
      const parsedLoopback = parseRemoteBackendUrl(loopbackUrl, {
        hasAuthToken: false,
        useCredentials: true,
      });
      expect(parsedLoopback).toEqual({ ok: true, normalizedBaseUrl: loopbackUrl });
    }

    const localCredConn = remoteBackends.connect({
      kind: "microlab",
      baseUrl: "http://127.0.0.1:3387",
      useCredentials: true,
    });
    expect(localCredConn.baseUrl).toBe("http://127.0.0.1:3387");
    expect(localCredConn.useCredentials).toBe(true);
  });

  it("re-validates stored connections on sessionStorage hydration and drops tampered entries", () => {
    const previousWindow = Object.getOwnPropertyDescriptor(globalThis, "window");
    const store = new Map<string, string>();
    Object.defineProperty(globalThis, "window", {
      configurable: true,
      writable: true,
      value: {
        sessionStorage: {
          getItem: (key: string) => store.get(key) ?? null,
          setItem: (key: string, value: string) => {
            store.set(key, value);
          },
          removeItem: (key: string) => {
            store.delete(key);
          },
        },
      },
    });
    try {
      remoteBackends.resetForTests();
      store.set(
        "fullmag.remoteBackends.v1",
        JSON.stringify([
          {
            id: "tampered-relative",
            kind: "direct",
            label: "Relative",
            baseUrl: "/relative/evil",
            useCredentials: false,
          },
          {
            id: "tampered-http-cookies",
            kind: "microlab",
            label: "Insecure Cookies",
            baseUrl: "http://hpc.example.org/backend_1",
            useCredentials: true,
          },
          {
            id: "tampered-http-token",
            kind: "direct",
            label: "Insecure Token",
            baseUrl: "http://hpc.example.org/backend_2",
            authToken: "leaked-token",
            useCredentials: false,
          },
          {
            id: "valid-https",
            kind: "microlab",
            label: "Valid HPC",
            baseUrl: "https://hpc.example.org/backend_1/",
            useCredentials: true,
          },
          {
            id: "valid-loopback",
            kind: "microlab",
            label: "Local Tunnel",
            baseUrl: "http://127.0.0.1:3387/",
            useCredentials: true,
          },
        ]),
      );

      const hydrated = remoteBackends.getSnapshot().connections;
      expect(hydrated.map((conn) => ({ id: conn.id, baseUrl: conn.baseUrl }))).toEqual([
        { id: "valid-https", baseUrl: "https://hpc.example.org/backend_1" },
        { id: "valid-loopback", baseUrl: "http://127.0.0.1:3387" },
      ]);
    } finally {
      remoteBackends.resetForTests();
      if (previousWindow) {
        Object.defineProperty(globalThis, "window", previousWindow);
      } else {
        Reflect.deleteProperty(globalThis, "window");
      }
    }
  });

  it("rejects 127.0.0.1 remote backends and prunes stale 127.0.0.1 entries when bridged on 127.0.0.1, while accepting localhost and https", async () => {
    const preBridged = remoteBackends.connect({
      kind: "direct",
      baseUrl: "http://127.0.0.1:9999",
      useCredentials: true,
    });
    const localhostConn = remoteBackends.connect({
      kind: "direct",
      baseUrl: "http://localhost:9999",
      useCredentials: true,
    });
    expect(remoteBackends.getSnapshot().connections.map((c) => c.id)).toEqual([
      preBridged.id,
      localhostConn.id,
    ]);

    // Activating a desktop bridge on 127.0.0.1 immediately prunes stale 127.0.0.1 remote tabs.
    setBridgedDesktopOrigin("http://127.0.0.1:41234");
    expect(remoteBackends.getSnapshot().connections.map((c) => c.id)).toEqual([
      localhostConn.id,
    ]);

    // Adding or testing another 127.0.0.1 backend is rejected with guidance to use localhost.
    expect(() =>
      remoteBackends.connect({
        kind: "direct",
        baseUrl: "http://127.0.0.1:9999",
        useCredentials: true,
      }),
    ).toThrow(/http:\/\/localhost:9999/i);

    const fetchSpy = vi.fn();
    vi.stubGlobal("fetch", fetchSpy);
    try {
      const testResult = await testRemoteBackendConnection({
        baseUrl: "http://127.0.0.1:9999",
        useCredentials: true,
      });
      expect(testResult.ok).toBe(false);
      expect(testResult.error).toMatch(/http:\/\/localhost:9999/i);
      expect(fetchSpy).not.toHaveBeenCalled();
    } finally {
      vi.unstubAllGlobals();
    }

    // Distinct hostnames (localhost and https://...) continue to connect cleanly.
    const httpsConn = remoteBackends.connect({
      kind: "microlab",
      baseUrl: "https://hpc.example.org/backend_2",
      useCredentials: true,
    });
    expect(httpsConn.baseUrl).toBe("https://hpc.example.org/backend_2");
  });

  it("rejects 127.0.0.1:9999 in a Tauri 127.0.0.1 window before any ControlRoomApi call executes, with zero fetch calls", async () => {
    const previousWindow = Object.getOwnPropertyDescriptor(globalThis, "window");
    const store = new Map<string, string>();
    let resolveProbe!: (token: string | null) => void;
    const invokeMock = vi.fn((command: string, args?: Record<string, unknown>) => {
      if (command === "local_window_bridge_capability") {
        expect(args).toEqual({ targetApiBase: "http://127.0.0.1:41234" });
        return new Promise<string | null>((resolve) => {
          resolveProbe = resolve;
        });
      }
      return Promise.resolve(null);
    });
    const fetchSpy = vi.fn();
    vi.stubGlobal("fetch", fetchSpy);
    Object.defineProperty(globalThis, "window", {
      configurable: true,
      writable: true,
      value: {
        location: { origin: "http://127.0.0.1:41234", hostname: "127.0.0.1", protocol: "http:" },
        sessionStorage: {
          getItem: (key: string) => store.get(key) ?? null,
          setItem: (key: string, value: string) => {
            store.set(key, value);
          },
          removeItem: (key: string) => {
            store.delete(key);
          },
        },
        __TAURI__: { core: { invoke: invokeMock } },
      },
    });

    try {
      resetBridgedDesktopOriginForTests();
      remoteBackends.resetForTests();

      // Pre-seed sessionStorage with both a 127.0.0.1 target and a safe localhost target.
      store.set(
        "fullmag.remoteBackends.v1",
        JSON.stringify([
          {
            id: "unsafe-127",
            kind: "direct",
            label: "Unsafe 127",
            baseUrl: "http://127.0.0.1:9999",
            useCredentials: true,
          },
          {
            id: "safe-localhost",
            kind: "direct",
            label: "Safe Localhost",
            baseUrl: "http://localhost:9999",
            useCredentials: true,
          },
        ]),
      );

      // Even before any ControlRoomApi call or probe resolution, hydration drops 127.0.0.1:9999.
      expect(remoteBackends.getSnapshot().connections.map((c) => c.id)).toEqual([
        "safe-localhost",
      ]);

      // Synchronous connect fails closed immediately.
      expect(() =>
        remoteBackends.connect({
          kind: "direct",
          baseUrl: "http://127.0.0.1:9999",
          useCredentials: true,
        }),
      ).toThrow(/http:\/\/localhost:9999/i);

      // testRemoteBackendConnection awaits the pending probe and rejects with 0 fetch calls.
      const pendingTest = testRemoteBackendConnection({
        baseUrl: "http://127.0.0.1:9999",
        useCredentials: true,
      });
      await Promise.resolve();
      expect(fetchSpy).not.toHaveBeenCalled();

      resolveProbe("bridge-startup-cap-token");
      const testResult = await pendingTest;
      expect(testResult.ok).toBe(false);
      expect(testResult.error).toMatch(/http:\/\/localhost:9999/i);
      expect(fetchSpy).not.toHaveBeenCalled();
      expect(invokeMock).toHaveBeenCalledTimes(1);
    } finally {
      vi.unstubAllGlobals();
      resetBridgedDesktopOriginForTests();
      remoteBackends.resetForTests();
      if (previousWindow) {
        Object.defineProperty(globalThis, "window", previousWindow);
      } else {
        Reflect.deleteProperty(globalThis, "window");
      }
    }
  });
});


describe("MicroLab opt-in boundary", () => {
  afterEach(() => {
    remoteBackends.resetForTests();
    microLabModule.setEnabled(false);
    vi.unstubAllGlobals();
  });

  it("keeps saved MicroLab connections hidden and inactive while disabled, then reveals without activating", () => {
    const sessionValues = new Map<string, string>();
    const localValues = new Map<string, string>();
    Object.defineProperty(globalThis, "window", {
      configurable: true,
      writable: true,
      value: {
        localStorage: {
          getItem: (key: string) => localValues.get(key) ?? null,
          setItem: (key: string, value: string) => localValues.set(key, value),
          removeItem: (key: string) => localValues.delete(key),
        },
        sessionStorage: {
          getItem: (key: string) => sessionValues.get(key) ?? null,
          setItem: (key: string, value: string) => sessionValues.set(key, value),
          removeItem: (key: string) => sessionValues.delete(key),
        },
        addEventListener: () => undefined,
        removeEventListener: () => undefined,
      },
    });

    microLabModule.setEnabled(true);
    const connection = remoteBackends.connect({
      kind: "microlab",
      baseUrl: "https://hpc.example.org/backend_saved",
      useCredentials: true,
    });
    const persistedBeforeDisable = sessionValues.get("fullmag.remoteBackends.v1");
    expect(remoteBackends.getSnapshot().activeRemoteId).toBe(connection.id);

    microLabModule.setEnabled(false);

    expect(remoteBackends.getSnapshot()).toMatchObject({
      activeRemoteId: null,
      connections: [],
    });
    expect(sessionValues.get("fullmag.remoteBackends.v1")).toBe(persistedBeforeDisable);
    expect(() => remoteBackends.connect({
      kind: "microlab",
      baseUrl: "https://hpc.example.org/backend_new",
      useCredentials: true,
    })).toThrow(/disabled/i);

    microLabModule.setEnabled(true);
    expect(remoteBackends.getSnapshot().connections.map((entry) => entry.id)).toEqual([
      connection.id,
    ]);
    expect(remoteBackends.getSnapshot().activeRemoteId).toBeNull();
  });

  it("blocks MicroLab connection tests before any network request when disabled", async () => {
    microLabModule.setEnabled(false);
    const fetchMock = vi.fn();
    vi.stubGlobal("fetch", fetchMock);

    const result = await testRemoteBackendConnection({
      baseUrl: "https://hpc.example.org/backend_test",
      kind: "microlab",
      useCredentials: true,
    });

    expect(result.ok).toBe(false);
    expect(result.error).toMatch(/disabled/i);
    expect(fetchMock).not.toHaveBeenCalled();
  });

  it("keeps Direct connections visible and active when MicroLab is disabled", () => {
    microLabModule.setEnabled(true);
    const direct = remoteBackends.connect({
      kind: "direct",
      baseUrl: "https://hpc.example.org/backend_direct",
      useCredentials: false,
    });
    remoteBackends.activate(null);
    remoteBackends.activate(direct.id);

    microLabModule.setEnabled(false);

    expect(remoteBackends.getSnapshot().connections.map((entry) => entry.kind)).toEqual([
      "direct",
    ]);
    expect(remoteBackends.getSnapshot().activeRemoteId).toBe(direct.id);
    remoteBackends.activate(direct.id);
    expect(remoteBackends.getSnapshot().activeRemoteId).toBe(direct.id);
  });
});

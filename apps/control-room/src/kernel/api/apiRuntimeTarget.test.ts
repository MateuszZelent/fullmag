import { describe, expect, it, vi } from "vitest";

import {
  awaitLocalBridgeProbe,
  getBridgedDesktopOrigin,
  parseRemoteBackendUrl,
  resetBridgedDesktopOriginForTests,
  resolveControlRoomApiBase,
  resolveControlRoomWebSocketUrl,
  resolveLocalWindowBridgeCapability,
  sameControlRoomApiBaseUrl,
  setBridgedDesktopOrigin,
  subscribeBridgedDesktopOrigin,
} from "./apiRuntimeTarget";

describe("control-room API runtime target", () => {
  it("uses an explicit control-room API base before browser origin", () => {
    expect(
      resolveControlRoomApiBase({
        env: {
          NEXT_PUBLIC_CONTROL_ROOM_API_BASE_URL: "http://localhost:8081/",
        },
        windowLocation: {
          host: "localhost:3000",
          origin: "http://localhost:3000",
          protocol: "http:",
        },
      }),
    ).toBe("http://localhost:8081");
  });

  it("keeps compatibility with existing runtime HTTP env names", () => {
    expect(
      resolveControlRoomApiBase({
        env: {
          NEXT_PUBLIC_RUNTIME_HTTP_BASE: "http://127.0.0.1:8081///",
        },
      }),
    ).toBe("http://127.0.0.1:8081");
  });

  it("accepts API base values that include the v2 path prefix", () => {
    expect(
      resolveControlRoomApiBase({
        env: {
          NEXT_PUBLIC_CONTROL_ROOM_API_BASE_URL: "http://localhost:8081/v2/",
        },
      }),
    ).toBe("http://localhost:8081");
  });

  it("keeps compatibility with the Fullmag launcher API env name", () => {
    expect(
      resolveControlRoomApiBase({
        env: {
          NEXT_PUBLIC_FULLMAG_API_URL: "http://localhost:8081/",
        },
      }),
    ).toBe("http://localhost:8081");
  });

  it("supports browser runtime config before falling back to origin", () => {
    expect(
      resolveControlRoomApiBase({
        windowConfig: { runtimeHttpBase: "https://api.fullmag.test/" },
        windowLocation: {
          host: "app.fullmag.test",
          origin: "https://app.fullmag.test",
          protocol: "https:",
        },
      }),
    ).toBe("https://api.fullmag.test");
  });

  it("lets browser runtime config override build-time API env", () => {
    expect(
      resolveControlRoomApiBase({
        env: {
          NEXT_PUBLIC_CONTROL_ROOM_API_BASE_URL: "http://localhost:8081",
        },
        windowConfig: { controlRoomApiBase: "http://localhost:8091" },
      }),
    ).toBe("http://localhost:8091");
  });

  it("uses the public dev proxy origin instead of a loopback API env", () => {
    expect(
      resolveControlRoomApiBase({
        env: {
          NODE_ENV: "development",
          NEXT_PUBLIC_CONTROL_ROOM_API_BASE_URL: "http://localhost:8081",
        },
        windowLocation: {
          host: "fullmag.amucontainers.orion.zfns.eu.org",
          origin: "https://fullmag.amucontainers.orion.zfns.eu.org",
          protocol: "https:",
        },
      }),
    ).toBe("https://fullmag.amucontainers.orion.zfns.eu.org");
  });

  it("defaults local development to the same-origin control-room proxy", () => {
    expect(
      resolveControlRoomApiBase({
        env: { NODE_ENV: "development" },
        windowLocation: {
          host: "localhost:3000",
          origin: "http://localhost:3000",
          protocol: "http:",
        },
      }),
    ).toBe("http://localhost:3000");
  });

  it("uses the same-origin proxy for standalone localhost frontends", () => {
    expect(
      resolveControlRoomApiBase({
        env: { NODE_ENV: "production" },
        windowLocation: {
          host: "localhost:3100",
          origin: "http://localhost:3100",
          protocol: "http:",
        },
      }),
    ).toBe("http://localhost:3100");
  });

  it("keeps localhost API origins as the API base", () => {
    expect(
      resolveControlRoomApiBase({
        env: { NODE_ENV: "production" },
        windowLocation: {
          host: "localhost:8081",
          origin: "http://localhost:8081",
          protocol: "http:",
        },
      }),
    ).toBe("http://localhost:8081");
  });

  it("builds realtime websocket URLs from API base URL", () => {
    expect(
      resolveControlRoomWebSocketUrl(
        "http://localhost:8081",
        "/v2/sessions/current/events/ws",
        "http://localhost:3000",
      ),
    ).toBe("ws://localhost:8081/v2/sessions/current/events/ws");
  });

  it("builds realtime websocket URLs through the same-origin proxy", () => {
    expect(
      resolveControlRoomWebSocketUrl(
        "http://localhost:3100",
        "/v2/sessions/current/events/ws",
      ),
    ).toBe("ws://localhost:3100/v2/sessions/current/events/ws");
  });

  it("builds realtime websocket URLs from the public dev proxy origin", () => {
    expect(
      resolveControlRoomWebSocketUrl(
        "https://fullmag.amucontainers.orion.zfns.eu.org",
        "/v2/sessions/current/events/ws",
      ),
    ).toBe(
      "wss://fullmag.amucontainers.orion.zfns.eu.org/v2/sessions/current/events/ws",
    );
  });

  it("rejects 127.0.0.1 remote backends when a desktop bridge on 127.0.0.1 is active, while accepting localhost and https targets", () => {
    resetBridgedDesktopOriginForTests();
    try {
      const viaOption = parseRemoteBackendUrl("http://127.0.0.1:9999", {
        bridgedDesktopOrigin: "http://127.0.0.1:41234",
        useCredentials: true,
      });
      expect(viaOption.ok).toBe(false);
      if (!viaOption.ok) {
        expect(viaOption.error).toContain("127.0.0.1");
        expect(viaOption.error).toContain("http://localhost:9999");
      }

      const httpsLoopbackIp = parseRemoteBackendUrl("https://127.0.0.1:9999", {
        bridgedDesktopOrigin: "http://127.0.0.1:41234",
      });
      expect(httpsLoopbackIp.ok).toBe(false);
      if (!httpsLoopbackIp.ok) {
        expect(httpsLoopbackIp.error).toContain("https://localhost:9999");
      }

      setBridgedDesktopOrigin("http://127.0.0.1:41234/workspace");
      expect(getBridgedDesktopOrigin()).toBe("http://127.0.0.1:41234");

      const viaState = parseRemoteBackendUrl("http://127.0.0.1:9999", {
        useCredentials: true,
      });
      expect(viaState.ok).toBe(false);
      if (!viaState.ok) {
        expect(viaState.error).toContain("http://localhost:9999");
      }

      expect(
        parseRemoteBackendUrl("http://localhost:9999", { useCredentials: true }),
      ).toEqual({
        ok: true,
        normalizedBaseUrl: "http://localhost:9999",
      });
      expect(
        parseRemoteBackendUrl("http://[::1]:9999", { useCredentials: true }),
      ).toEqual({
        ok: true,
        normalizedBaseUrl: "http://[::1]:9999",
      });
      expect(
        parseRemoteBackendUrl("https://hpc.example.org/backend_1", {
          useCredentials: true,
        }),
      ).toEqual({
        ok: true,
        normalizedBaseUrl: "https://hpc.example.org/backend_1",
      });
    } finally {
      resetBridgedDesktopOriginForTests();
    }
  });

  it("fails closed on Tauri 127.0.0.1 startup while bridge probe is pending and clears only if confirmed unbridged", async () => {
    const previousWindow = Object.getOwnPropertyDescriptor(globalThis, "window");
    resetBridgedDesktopOriginForTests();

    try {
      // 1. Bridged Tauri window: fails closed BEFORE probe settles, and probing
      // another loopback origin does not clobber the 127.0.0.1 probe.
      let resolveBridge!: (token: string | null) => void;
      const bridgedInvoke = vi.fn((command: string, args?: Record<string, unknown>) => {
        if (command === "local_window_bridge_capability") {
          if (args?.targetApiBase === "http://127.0.0.1:41234") {
            return new Promise<string | null>((resolve) => {
              resolveBridge = resolve;
            });
          }
          return Promise.resolve(null);
        }
        return Promise.resolve(null);
      });
      Object.defineProperty(globalThis, "window", {
        configurable: true,
        writable: true,
        value: {
          location: { origin: "http://127.0.0.1:41234", hostname: "127.0.0.1", protocol: "http:" },
          __TAURI__: { core: { invoke: bridgedInvoke } },
        },
      });

      // Immediately fail-closed before any REST call or IPC resolution.
      expect(getBridgedDesktopOrigin()).toBe("http://127.0.0.1:41234");
      const pendingParse = parseRemoteBackendUrl("http://127.0.0.1:9999", {
        useCredentials: true,
      });
      expect(pendingParse.ok).toBe(false);

      // Probing a different loopback origin must not clobber the pending 127.0.0.1 probe.
      expect(await resolveLocalWindowBridgeCapability("http://localhost:8081")).toBeNull();
      expect(getBridgedDesktopOrigin()).toBe("http://127.0.0.1:41234");

      const probeAwaiter = awaitLocalBridgeProbe();
      resolveBridge("bridge-cap-token-abc");
      expect(await probeAwaiter).toBe("http://127.0.0.1:41234");
      expect(getBridgedDesktopOrigin()).toBe("http://127.0.0.1:41234");
      expect(
        parseRemoteBackendUrl("http://127.0.0.1:9999", { useCredentials: true }).ok,
      ).toBe(false);

      // 2. Unbridged Tauri 127.0.0.1 window: fails closed while pending, then
      // clears back to null and notifies subscribers once confirmed unbridged.
      resetBridgedDesktopOriginForTests();
      let resolveUnbridged!: (token: string | null) => void;
      const unbridgedInvoke = vi.fn(
        () =>
          new Promise<string | null>((resolve) => {
            resolveUnbridged = resolve;
          }),
      );
      Object.defineProperty(globalThis, "window", {
        configurable: true,
        writable: true,
        value: {
          location: { origin: "http://127.0.0.1:8081", hostname: "127.0.0.1", protocol: "http:" },
          __TAURI__: { core: { invoke: unbridgedInvoke } },
        },
      });

      const onChange = vi.fn();
      const unsubscribe = subscribeBridgedDesktopOrigin(onChange);
      try {
        expect(getBridgedDesktopOrigin()).toBe("http://127.0.0.1:8081");
        const unbridgedAwaiter = awaitLocalBridgeProbe();
        resolveUnbridged(null);
        expect(await unbridgedAwaiter).toBeNull();
        expect(getBridgedDesktopOrigin()).toBeNull();
        expect(onChange).toHaveBeenCalled();
        expect(
          parseRemoteBackendUrl("http://127.0.0.1:9999", { useCredentials: true }),
        ).toEqual({
          ok: true,
          normalizedBaseUrl: "http://127.0.0.1:9999",
        });
      } finally {
        unsubscribe();
      }
    } finally {
      resetBridgedDesktopOriginForTests();
      if (previousWindow) {
        Object.defineProperty(globalThis, "window", previousWindow);
      } else {
        Reflect.deleteProperty(globalThis, "window");
      }
    }
  });

  it("compares full normalized deployment base URLs including reverse-proxy path prefixes", () => {
    expect(
      sameControlRoomApiBaseUrl(
        "https://proxy.example/team-a",
        "https://proxy.example/team-a/",
      ),
    ).toBe(true);
    expect(
      sameControlRoomApiBaseUrl(
        "https://PROXY.EXAMPLE:443/team-a/v2/",
        "https://proxy.example/team-a",
      ),
    ).toBe(true);
    expect(
      sameControlRoomApiBaseUrl(
        "https://proxy.example/team-a",
        "https://proxy.example/team-b",
      ),
    ).toBe(false);
    expect(
      sameControlRoomApiBaseUrl(
        "https://proxy.example/team-a",
        "https://proxy.example/team-a-2",
      ),
    ).toBe(false);
    expect(
      sameControlRoomApiBaseUrl(
        "https://proxy.example/team-a",
        "https://proxy.example",
      ),
    ).toBe(false);
  });
});

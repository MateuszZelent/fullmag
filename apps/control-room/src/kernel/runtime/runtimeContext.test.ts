import { describe, expect, it, vi } from "vitest";

import type {
  PublicRuntimeContextResource,
  RuntimeContextResource,
} from "../api/apiTypes";
import { ControlRoomApiError } from "../api/ControlRoomApi";
import {
  RuntimeContextController,
  canUseLocalDesktopFs,
  isLoopbackHostUrl,
  isRemoteBackend,
  needsSameOriginAuthGate,
  sameOriginSessionTokenStorageKey,
  type RuntimeContextApiClient,
} from "./runtimeContext";

function createMemoryStorage() {
  const map = new Map<string, string>();
  return {
    map,
    getItem: vi.fn((key: string) => map.get(key) ?? null),
    setItem: vi.fn((key: string, value: string) => {
      map.set(key, value);
    }),
    removeItem: vi.fn((key: string) => {
      map.delete(key);
    }),
  };
}

function runtimeResource(
  overrides: Partial<RuntimeContextResource> = {},
): RuntimeContextResource {
  return {
    auth_required: true,
    browse_root_locked: true,
    capabilities: {
      multipart_upload: true,
      server_file_browser: true,
      server_project_io: true,
      session_files: true,
      streaming_download: true,
    },
    data_root: "/scratch/fullmag",
    extra_data_roots: ["/shared/meshes"],
    hostname: "pcss-node-01",
    max_text_read_bytes: 2 * 1024 * 1024,
    max_upload_bytes: 512 * 1024 * 1024,
    path_separator: "/",
    platform_os: "linux",
    schema_version: "1.0.0",
    server_mode: "remote",
    static_ui_enabled: true,
    ...overrides,
  };
}

function createMockApi(options: {
  baseUrl?: string;
  initialToken?: string | null;
  publicContext?: () => Promise<PublicRuntimeContextResource>;
  runtimeContext?: () => Promise<RuntimeContextResource>;
} = {}) {
  let token: string | null = options.initialToken ?? null;
  const getPublicContext = vi.fn(
    options.publicContext ??
      (async (): Promise<PublicRuntimeContextResource> => ({
        auth_required: true,
        schema_version: "1.0.0",
        server_mode: "remote",
        static_ui_enabled: true,
      })),
  );
  const getRuntimeContext = vi.fn(
    options.runtimeContext ?? (async () => runtimeResource()),
  );
  const api: RuntimeContextApiClient = {
    getAuthToken: () => token,
    getBaseUrl: () => options.baseUrl ?? "https://pcss.example.org:8443",
    setAuthToken: vi.fn((next: string | null) => {
      token = next;
    }),
    platform: {
      getPublicContext,
      getRuntimeContext,
    },
  };
  return { api, getPublicContext, getRuntimeContext };
}

describe("runtimeContext pure topology predicates", () => {
  it("recognizes loopback HTTP(S) URLs strictly", () => {
    expect(isLoopbackHostUrl("http://localhost:3100")).toBe(true);
    expect(isLoopbackHostUrl("http://127.0.0.1:8081")).toBe(true);
    expect(isLoopbackHostUrl("https://[::1]:8443")).toBe(true);
    expect(isLoopbackHostUrl("https://pcss.example.org")).toBe(false);
    expect(isLoopbackHostUrl("http://10.0.0.12:8081")).toBe(false);
    expect(isLoopbackHostUrl("ws://localhost:8081")).toBe(false);
    expect(isLoopbackHostUrl("not-a-url")).toBe(false);
  });

  it("enforces fail-closed canUseLocalDesktopFs across all topologies", () => {
    // 1. Desktop Tauri + local loopback backend confirmed local -> allowed
    expect(
      canUseLocalDesktopFs({
        hasTauriBridge: true,
        isExplicitRemote: false,
        isLoopbackApiBase: true,
        serverMode: "local",
      }),
    ).toBe(true);

    // 2. Desktop Tauri + explicit remote tab over SSH tunnel (127.0.0.1) -> denied
    expect(
      canUseLocalDesktopFs({
        hasTauriBridge: true,
        isExplicitRemote: true,
        isLoopbackApiBase: true,
        serverMode: "local",
      }),
    ).toBe(false);

    // 3. Desktop Tauri + loopback backend running --mode remote -> denied
    expect(
      canUseLocalDesktopFs({
        hasTauriBridge: true,
        isExplicitRemote: false,
        isLoopbackApiBase: true,
        serverMode: "remote",
      }),
    ).toBe(false);

    // 4. Desktop Tauri + loopback backend running --mode remote-controlled -> denied
    expect(
      canUseLocalDesktopFs({
        hasTauriBridge: true,
        isExplicitRemote: false,
        isLoopbackApiBase: true,
        serverMode: "remote-controlled",
      }),
    ).toBe(false);

    // 5. Browser + local loopback dev backend -> denied (no Tauri bridge)
    expect(
      canUseLocalDesktopFs({
        hasTauriBridge: false,
        isExplicitRemote: false,
        isLoopbackApiBase: true,
        serverMode: "local",
      }),
    ).toBe(false);

    // 6. Browser + same-origin remote backend -> denied
    expect(
      canUseLocalDesktopFs({
        hasTauriBridge: false,
        isExplicitRemote: false,
        isLoopbackApiBase: false,
        serverMode: "remote",
      }),
    ).toBe(false);

    // 7. Fail-closed before discovery completes (serverMode: "unknown") -> denied
    expect(
      canUseLocalDesktopFs({
        hasTauriBridge: true,
        isExplicitRemote: false,
        isLoopbackApiBase: true,
        serverMode: "unknown",
      }),
    ).toBe(false);
  });

  it("classifies remote backends and same-origin auth gate accurately", () => {
    expect(
      isRemoteBackend({
        isExplicitRemote: false,
        isLoopbackApiBase: true,
        isLoopbackWindowOrigin: true,
        serverMode: "local",
      }),
    ).toBe(false);

    expect(
      isRemoteBackend({
        isExplicitRemote: true,
        isLoopbackApiBase: true,
        isLoopbackWindowOrigin: true,
        serverMode: "local",
      }),
    ).toBe(true);

    expect(
      isRemoteBackend({
        isExplicitRemote: false,
        isLoopbackApiBase: true,
        isLoopbackWindowOrigin: true,
        serverMode: "remote-controlled",
      }),
    ).toBe(true);

    expect(
      needsSameOriginAuthGate({
        authRequired: true,
        authenticated: false,
        isExplicitRemote: false,
      }),
    ).toBe(true);

    expect(
      needsSameOriginAuthGate({
        authRequired: true,
        authenticated: false,
        isExplicitRemote: true,
      }),
    ).toBe(false);
  });
});

describe("RuntimeContextController", () => {
  it("pauses at auth_required without fetching runtime-context when public-context requires auth and no token is stored", async () => {
    const storage = createMemoryStorage();
    const { api, getPublicContext, getRuntimeContext } = createMockApi();
    const controller = new RuntimeContextController({
      api,
      hasTauriBridge: false,
      isExplicitRemote: false,
      sessionStorage: storage,
      windowOrigin: "https://pcss.example.org:8443",
    });

    const snapshot = await controller.refresh();

    expect(getPublicContext).toHaveBeenCalledOnce();
    expect(getRuntimeContext).not.toHaveBeenCalled();
    expect(snapshot.status).toBe("auth_required");
    expect(snapshot.authRequired).toBe(true);
    expect(snapshot.authenticated).toBe(false);
    expect(snapshot.serverMode).toBe("remote");
    expect(needsSameOriginAuthGate(snapshot)).toBe(true);
  });

  it("verifies token on signInWithToken, stores it only in sessionStorage per origin, and clears on signOut", async () => {
    const storage = createMemoryStorage();
    const { api, getRuntimeContext } = createMockApi();
    const origin = "https://pcss.example.org:8443";
    const controller = new RuntimeContextController({
      api,
      hasTauriBridge: false,
      isExplicitRemote: false,
      sessionStorage: storage,
      windowOrigin: origin,
    });

    await controller.refresh();
    const ok = await controller.signInWithToken("  pcss-secret-token  ");

    expect(ok).toBe(true);
    expect(getRuntimeContext).toHaveBeenCalledOnce();
    expect(api.getAuthToken()).toBe("pcss-secret-token");
    expect(storage.map.get(sameOriginSessionTokenStorageKey(origin))).toBe(
      "pcss-secret-token",
    );
    expect(controller.getSnapshot().status).toBe("ready");
    expect(controller.getSnapshot().authenticated).toBe(true);
    expect(controller.getSnapshot().dataRoot).toBe("/scratch/fullmag");
    expect(controller.getSnapshot().capabilities.server_file_browser).toBe(true);
    expect(needsSameOriginAuthGate(controller.getSnapshot())).toBe(false);

    controller.signOut();
    expect(api.getAuthToken()).toBeNull();
    expect(storage.map.has(sameOriginSessionTokenStorageKey(origin))).toBe(false);
    expect(controller.getSnapshot().status).toBe("auth_required");
    expect(controller.getSnapshot().authenticated).toBe(false);
  });

  it("rejects invalid token on 401 and clears any stale sessionStorage token", async () => {
    const storage = createMemoryStorage();
    const origin = "https://pcss.example.org:8443";
    storage.map.set(sameOriginSessionTokenStorageKey(origin), "stale-token");

    const { api } = createMockApi({
      runtimeContext: async () => {
        throw new ControlRoomApiError("Unauthorized", 401);
      },
    });
    const controller = new RuntimeContextController({
      api,
      hasTauriBridge: false,
      isExplicitRemote: false,
      sessionStorage: storage,
      windowOrigin: origin,
    });

    // Stored token was primed into api during construction
    expect(api.getAuthToken()).toBe("stale-token");

    const afterBootstrap = await controller.refresh();
    expect(afterBootstrap.status).toBe("auth_required");
    expect(afterBootstrap.authenticated).toBe(false);
    expect(afterBootstrap.authError).toContain("rejected");
    expect(api.getAuthToken()).toBeNull();
    expect(storage.map.has(sameOriginSessionTokenStorageKey(origin))).toBe(false);

    const signInOk = await controller.signInWithToken("wrong-token");
    expect(signInOk).toBe(false);
    expect(api.getAuthToken()).toBeNull();
    expect(controller.getSnapshot().authError).toContain("Invalid or expired");
  });

  it("loads local context directly when auth_required is false", async () => {
    const storage = createMemoryStorage();
    const { api, getRuntimeContext } = createMockApi({
      baseUrl: "http://127.0.0.1:8081",
      publicContext: async () => ({
        auth_required: false,
        schema_version: "1.0.0",
        server_mode: "local",
        static_ui_enabled: false,
      }),
      runtimeContext: async () =>
        runtimeResource({
          auth_required: false,
          browse_root_locked: false,
          data_root: "/home/user/fullmag",
          server_mode: "local",
          static_ui_enabled: false,
        }),
    });

    const controller = new RuntimeContextController({
      api,
      hasTauriBridge: true,
      isExplicitRemote: false,
      sessionStorage: storage,
      windowOrigin: "http://localhost:3100",
    });

    const snapshot = await controller.refresh();
    expect(getRuntimeContext).toHaveBeenCalledOnce();
    expect(snapshot.status).toBe("ready");
    expect(snapshot.serverMode).toBe("local");
    expect(canUseLocalDesktopFs(snapshot)).toBe(true);
    expect(isRemoteBackend(snapshot)).toBe(false);
  });
});

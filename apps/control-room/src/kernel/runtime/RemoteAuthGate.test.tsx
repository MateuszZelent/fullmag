// @vitest-environment jsdom

import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";

import {
  useAuthenticatedBlobUrl,
  type AuthenticatedBinaryFetchClient,
} from "../api/authenticatedMedia";
import { ControlRoomApiError } from "../api/ControlRoomApi";
import {
  RuntimeContextController,
  type RuntimeContextApiClient,
} from "./runtimeContext";
import { RemoteAuthGate } from "./RemoteAuthGate";

function createMemoryStorage() {
  const map = new Map<string, string>();
  return {
    map,
    getItem: (key: string) => map.get(key) ?? null,
    setItem: (key: string, value: string) => {
      map.set(key, value);
    },
    removeItem: (key: string) => {
      map.delete(key);
    },
  };
}

function setNativeInputValue(input: HTMLInputElement, value: string): void {
  const descriptor = Object.getOwnPropertyDescriptor(
    window.HTMLInputElement.prototype,
    "value",
  );
  descriptor?.set?.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

function BlobUrlProbe({
  client,
  path,
}: {
  readonly client: AuthenticatedBinaryFetchClient | null;
  readonly path: string | null;
}) {
  const state = useAuthenticatedBlobUrl(client, path);
  return (
    <div
      data-error={state.error?.message ?? ""}
      data-loading={String(state.loading)}
      data-testid="blob-probe"
      data-url={state.url ?? ""}
    />
  );
}

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  document.body.innerHTML = "";
});

describe("RemoteAuthGate", () => {
  it("submits user-entered token, displays 401 errors, and unlocks after valid sign-in", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const storage = createMemoryStorage();
    let token: string | null = null;
    const api: RuntimeContextApiClient = {
      getAuthToken: () => token,
      getBaseUrl: () => "https://pcss.example.org",
      setAuthToken: (next) => {
        token = next;
      },
      platform: {
        getPublicContext: vi.fn(async () => ({
          auth_required: true,
          schema_version: "1.0.0",
          server_mode: "remote" as const,
          static_ui_enabled: true,
        })),
        getRuntimeContext: vi.fn(async () => {
          if (token !== "valid-pcss-token") {
            throw new ControlRoomApiError("Unauthorized", 401);
          }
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
            extra_data_roots: [],
            hostname: "pcss-01",
            max_text_read_bytes: 2 * 1024 * 1024,
            max_upload_bytes: 512 * 1024 * 1024,
            path_separator: "/",
            platform_os: "linux",
            schema_version: "1.0.0",
            server_mode: "remote" as const,
            static_ui_enabled: true,
          };
        }),
      },
    };

    const controller = new RuntimeContextController({
      api,
      hasTauriBridge: false,
      isExplicitRemote: false,
      sessionStorage: storage,
      windowOrigin: "https://pcss.example.org",
    });
    await controller.refresh();

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);

    await act(async () => {
      root.render(
        <RemoteAuthGate context={controller.getSnapshot()} controller={controller} />,
      );
    });

    const input = container.querySelector<HTMLInputElement>('input[name="fullmag-api-token"]');
    const submit = container.querySelector<HTMLButtonElement>('button[type="submit"]');
    expect(input).not.toBeNull();
    expect(submit).not.toBeNull();
    expect(submit?.disabled).toBe(true);

    await act(async () => {
      setNativeInputValue(input!, "wrong-token");
    });
    expect(submit?.disabled).toBe(false);

    await act(async () => {
      submit!.click();
    });
    await act(async () => {
      root.render(
        <RemoteAuthGate context={controller.getSnapshot()} controller={controller} />,
      );
    });

    const alert = container.querySelector('[role="alert"]');
    expect(alert?.textContent).toMatch(/invalid or expired/i);
    expect(token).toBeNull();

    await act(async () => {
      setNativeInputValue(input!, "valid-pcss-token");
    });
    await act(async () => {
      submit!.click();
    });

    expect(controller.getSnapshot().authenticated).toBe(true);
    expect(controller.getSnapshot().status).toBe("ready");
    expect(token).toBe("valid-pcss-token");

    await act(async () => {
      root.unmount();
    });
  });
});

describe("useAuthenticatedBlobUrl", () => {
  it("loads an authenticated blob URL and revokes it on unmount", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const createObjectURL = vi.fn(() => "blob:thumb-1");
    const revokeObjectURL = vi.fn();
    vi.stubGlobal("URL", Object.assign(URL, { createObjectURL, revokeObjectURL }));

    const fetchAuthenticatedResponse = vi.fn(
      async () =>
        new Response(new Uint8Array([137, 80, 78, 71]), {
          headers: { "content-type": "image/png" },
          status: 200,
        }),
    );
    const client: AuthenticatedBinaryFetchClient = {
      fetchAuthenticatedResponse,
      resourceCacheScope: "test-scope-1",
    };

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);

    await act(async () => {
      root.render(
        <BlobUrlProbe client={client} path="/v2/workspace/items/42/thumbnail" />,
      );
    });
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });

    const probe = container.querySelector('[data-testid="blob-probe"]');
    expect(probe?.getAttribute("data-url")).toBe("blob:thumb-1");
    expect(probe?.getAttribute("data-loading")).toBe("false");
    expect(fetchAuthenticatedResponse).toHaveBeenCalledOnce();

    await act(async () => {
      root.unmount();
    });
    expect(revokeObjectURL).toHaveBeenCalledWith("blob:thumb-1");
  });
});

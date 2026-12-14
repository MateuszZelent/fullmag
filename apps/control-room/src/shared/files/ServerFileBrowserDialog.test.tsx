// @vitest-environment jsdom

import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { ControlRoomApi } from "@/kernel/api/ControlRoomApi";
import type {
  ServerFsBrowseResponse,
  ServerFsRootsResponse,
} from "@/kernel/api/apiTypes";
import { KernelContext } from "@/kernel/KernelContext";
import {
  DEFAULT_SERVER_RUNTIME_CONTEXT,
  type ResolvedRuntimeContext,
} from "@/kernel/runtime/runtimeContext";
import { createServerFileBrowserBridge } from "@/kernel/runtime/serverFileBrowserBridge";
import type { KernelApi } from "@/kernel/types";

import {
  buildRootAnchoredBreadcrumbs,
  loadRecentServerLocations,
  recordRecentServerLocation,
  resolveSaveFileName,
  splitFileNameForDisplay,
} from "./ServerFileBrowserDialog.model";
import { ServerFileBrowserDialog } from "./ServerFileBrowserDialog";
import { ServerFileBrowserHost } from "./ServerFileBrowserHost";

function createMemoryStorage() {
  const map = new Map<string, string>();
  return {
    getItem: (key: string) => map.get(key) ?? null,
    setItem: (key: string, value: string) => {
      map.set(key, value);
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

function makeMockKernel(options: {
  baseUrl?: string;
  browseResponses?: Record<string, ServerFsBrowseResponse>;
  rootsResponse?: ServerFsRootsResponse;
  runtimeContextOverrides?: Partial<ResolvedRuntimeContext>;
} = {}) {
  const baseUrl = options.baseUrl ?? "https://pcss.example.org";
  const rootsResponse: ServerFsRootsResponse = options.rootsResponse ?? {
    browse_root_locked: true,
    default_path: "/scratch/fullmag",
    roots: [
      {
        id: "data_root",
        kind: "data_root",
        label: "Data Root",
        path: "/scratch/fullmag",
        writable: true,
      },
      {
        id: "current_session",
        kind: "current_session",
        label: "Current Session",
        path: "/scratch/fullmag/.fullmag-sessions/sess-1",
        writable: true,
      },
    ],
  };

  const defaultBrowse: ServerFsBrowseResponse = {
    browse_root_locked: true,
    current_path: "/scratch/fullmag",
    entries: [
      {
        kind: "dir",
        modified_unix_ms: 1700000000000,
        name: "projects",
        path: "/scratch/fullmag/projects",
        readable: true,
        size_bytes: null,
        writable: true,
      },
      {
        kind: "project",
        modified_unix_ms: 1700000000000,
        name: "existing.fms",
        path: "/scratch/fullmag/existing.fms",
        readable: true,
        size_bytes: 2048,
        writable: true,
      },
    ],
    parent_path: null,
    root_id: "data_root",
    truncated: false,
  };

  const roots = vi.fn(async () => rootsResponse);
  const browse = vi.fn(async (query?: { path?: string }) => {
    const requested = query?.path ?? rootsResponse.default_path;
    return options.browseResponses?.[requested] ?? defaultBrowse;
  });
  const mkdir = vi.fn(async () => ({
    kind: "dir" as const,
    name: "new-folder",
    path: "/scratch/fullmag/new-folder",
    readable: true,
    writable: true,
  }));
  const deleteEntry = vi.fn(async () => ({
    deleted_path: "/scratch/fullmag/existing.fms",
    was_dir: false,
  }));
  const downloadToDevice = vi.fn(async () => ({
    byteLength: 2048,
    contentType: "application/zip",
    fileName: "existing.fms",
  }));

  const api = {
    fs: {
      browse,
      deleteEntry,
      downloadToDevice,
      mkdir,
      rename: vi.fn(),
      roots,
      upload: vi.fn(),
    },
    getActiveSessionId: () => "sess-1",
    getBaseUrl: () => baseUrl,
    resourceCacheScope: `${baseUrl}::test`,
  } as unknown as ControlRoomApi;

  const runtimeSnapshot: ResolvedRuntimeContext = {
    ...DEFAULT_SERVER_RUNTIME_CONTEXT,
    browseRootLocked: true,
    capabilities: {
      multipart_upload: true,
      server_file_browser: true,
      server_project_io: true,
      session_files: true,
      streaming_download: true,
    },
    dataRoot: "/scratch/fullmag",
    hasTauriBridge: false,
    hostname: "pcss-01",
    isExplicitRemote: false,
    isLoopbackApiBase: false,
    isLoopbackWindowOrigin: false,
    pathSeparator: "/",
    platformOs: "linux",
    serverMode: "remote",
    status: "ready",
    ...options.runtimeContextOverrides,
  };

  const bridge = createServerFileBrowserBridge();
  const kernel = {
    api,
    hasServerFileBrowserHost: bridge.hasHost,
    registerServerFileBrowserHost: bridge.registerHost,
    requestServerFileBrowser: bridge.request,
    runtimeContext: {
      getServerSnapshot: () => runtimeSnapshot,
      getSnapshot: () => runtimeSnapshot,
      subscribe: () => () => undefined,
    },
  } as unknown as KernelApi;

  return { api, browse, deleteEntry, kernel, mkdir, roots };
}

async function flushMicrotasks() {
  for (let i = 0; i < 6; i += 1) {
    await Promise.resolve();
  }
}

afterEach(() => {
  vi.restoreAllMocks();
  document.body.innerHTML = "";
});

describe("ServerFileBrowserDialog model helpers", () => {
  it("clamps breadcrumbs strictly at the authorized jail root", () => {
    const roots = [
      {
        id: "data_root",
        kind: "data_root" as const,
        label: "Data Root",
        path: "/scratch/users/alice",
        writable: true,
      },
    ];

    expect(
      buildRootAnchoredBreadcrumbs("/scratch/users/alice", roots, "data_root"),
    ).toEqual([
      {
        isCurrent: true,
        isRoot: true,
        label: "Data Root",
        path: "/scratch/users/alice",
      },
    ]);

    expect(
      buildRootAnchoredBreadcrumbs(
        "/scratch/users/alice/projects/spin-wave",
        roots,
        "data_root",
      ),
    ).toEqual([
      {
        isCurrent: false,
        isRoot: true,
        label: "Data Root",
        path: "/scratch/users/alice",
      },
      {
        isCurrent: false,
        isRoot: false,
        label: "projects",
        path: "/scratch/users/alice/projects",
      },
      {
        isCurrent: true,
        isRoot: false,
        label: "spin-wave",
        path: "/scratch/users/alice/projects/spin-wave",
      },
    ]);
  });

  it("sanitizes save filenames, appends default extensions, and isolates recent locations per apiBaseUrl", () => {
    expect(resolveSaveFileName("my-study", ".fms")).toEqual({
      error: null,
      fileName: "my-study.fms",
    });
    expect(resolveSaveFileName("my-study.fms", ".fms")).toEqual({
      error: null,
      fileName: "my-study.fms",
    });
    expect(resolveSaveFileName("../escape", ".fms").error).not.toBeNull();
    expect(resolveSaveFileName("a/b", ".fms").error).not.toBeNull();
    expect(resolveSaveFileName("CON", ".fms").error).not.toBeNull();

    expect(splitFileNameForDisplay("very-long-dataset.zarr.zip")).toEqual({
      extension: ".zarr.zip",
      stem: "very-long-dataset",
    });

    const storage = createMemoryStorage();
    recordRecentServerLocation(
      "https://pcss.example.org",
      "/scratch/runs",
      "runs",
      storage,
    );
    recordRecentServerLocation(
      "http://localhost:8081",
      "/home/dev/local-runs",
      "local-runs",
      storage,
    );

    expect(
      loadRecentServerLocations("https://pcss.example.org", storage).map(
        (entry) => entry.path,
      ),
    ).toEqual(["/scratch/runs"]);
    expect(
      loadRecentServerLocations("http://localhost:8081", storage).map(
        (entry) => entry.path,
      ),
    ).toEqual(["/home/dev/local-runs"]);
  });
});

describe("ServerFileBrowserDialog & ServerFileBrowserHost", () => {
  it("hides System dialog button unconditionally when canUseLocalDesktopFs is false and shows it only in local desktop mode", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const onNative = vi.fn();

    // 1. Remote mode -> System dialog button MUST NOT be rendered.
    const remote = makeMockKernel({
      runtimeContextOverrides: {
        hasTauriBridge: true,
        isLoopbackApiBase: true,
        serverMode: "remote",
      },
    });
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);

    await act(async () => {
      root.render(
        <KernelContext.Provider value={remote.kernel}>
          <ServerFileBrowserDialog
            mode="open-project"
            onConfirm={vi.fn()}
            onOpenChange={vi.fn()}
            onRequestNativeSystemDialog={onNative}
            open
          />
        </KernelContext.Provider>,
      );
      await flushMicrotasks();
    });

    expect(
      document.body.querySelector('[data-slot="system-dialog-fallback-btn"]'),
    ).toBeNull();
    expect(
      document.body.querySelector('[data-scope="remote"]')?.textContent,
    ).toContain("REMOTE · pcss-01");

    // 2. Local Tauri + loopback + serverMode: "local" -> System dialog button rendered.
    const localDesktop = makeMockKernel({
      baseUrl: "http://127.0.0.1:8081",
      runtimeContextOverrides: {
        hasTauriBridge: true,
        isExplicitRemote: false,
        isLoopbackApiBase: true,
        isLoopbackWindowOrigin: true,
        serverMode: "local",
      },
    });
    await act(async () => {
      root.render(
        <KernelContext.Provider value={localDesktop.kernel}>
          <ServerFileBrowserDialog
            mode="open-project"
            onConfirm={vi.fn()}
            onOpenChange={vi.fn()}
            onRequestNativeSystemDialog={onNative}
            open
          />
        </KernelContext.Provider>,
      );
      await flushMicrotasks();
    });

    const fallbackBtn = document.body.querySelector<HTMLButtonElement>(
      '[data-slot="system-dialog-fallback-btn"]',
    );
    expect(fallbackBtn).not.toBeNull();
    await act(async () => {
      fallbackBtn!.click();
    });
    expect(onNative).toHaveBeenCalledOnce();

    await act(async () => {
      root.unmount();
    });
  });

  it("auto-appends .fms in save-project mode and requires AlertDialog overwrite confirmation on collision", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const { kernel } = makeMockKernel();
    const onConfirm = vi.fn();
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);

    await act(async () => {
      root.render(
        <KernelContext.Provider value={kernel}>
          <ServerFileBrowserDialog
            defaultFileName="existing"
            mode="save-project"
            onConfirm={onConfirm}
            onOpenChange={vi.fn()}
            open
          />
        </KernelContext.Provider>,
      );
      await flushMicrotasks();
    });

    const confirmBtn = document.body.querySelector<HTMLButtonElement>(
      '[data-slot="server-browser-confirm-btn"]',
    );
    expect(confirmBtn).not.toBeNull();
    expect(confirmBtn?.disabled).toBe(false);

    // Click Save -> should open Overwrite AlertDialog, not call onConfirm yet!
    await act(async () => {
      confirmBtn!.click();
      await flushMicrotasks();
    });

    expect(onConfirm).not.toHaveBeenCalled();
    const overwriteDialog = document.body.querySelector(
      '[data-slot="server-browser-overwrite-alert"]',
    );
    expect(overwriteDialog).not.toBeNull();

    const overwriteAction = overwriteDialog?.querySelector<HTMLButtonElement>(
      '[data-slot="alert-dialog-action"]',
    );
    expect(overwriteAction).not.toBeNull();

    await act(async () => {
      overwriteAction!.click();
      await flushMicrotasks();
    });

    expect(onConfirm).toHaveBeenCalledWith(
      expect.objectContaining({
        name: "existing.fms",
        overwrite: true,
        overwriteConfirmed: true,
        path: "/scratch/fullmag/existing.fms",
      }),
    );

    await act(async () => {
      root.unmount();
    });
  });

  it("supports select-dir mode and resolves kernel.requestServerFileBrowser through ServerFileBrowserHost", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const { kernel } = makeMockKernel();
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);

    await act(async () => {
      root.render(
        <KernelContext.Provider value={kernel}>
          <ServerFileBrowserHost kernel={kernel} />
        </KernelContext.Provider>,
      );
    });

    expect(kernel.hasServerFileBrowserHost?.()).toBe(true);

    let selectionPromise!: ReturnType<NonNullable<KernelApi["requestServerFileBrowser"]>>;
    await act(async () => {
      selectionPromise = kernel.requestServerFileBrowser!({
        initialFileName: "fresh-project",
        mode: "save-file",
        defaultExtension: ".fms",
        title: "Save Fresh Project",
      });
      await flushMicrotasks();
    });

    const input = document.body.querySelector<HTMLInputElement>(
      ".fm-file-browser__save-input",
    );
    expect(input).not.toBeNull();
    await act(async () => {
      setNativeInputValue(input!, "brand-new");
    });

    const confirmBtn = document.body.querySelector<HTMLButtonElement>(
      '[data-slot="server-browser-confirm-btn"]',
    );
    await act(async () => {
      confirmBtn!.click();
      await flushMicrotasks();
    });

    await expect(selectionPromise).resolves.toEqual(
      expect.objectContaining({
        kind: "new_file",
        name: "brand-new.fms",
        overwrite: false,
        path: "/scratch/fullmag/brand-new.fms",
      }),
    );

    await act(async () => {
      root.unmount();
    });
  });
});

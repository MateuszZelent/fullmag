// @vitest-environment jsdom
import { act, type ComponentProps, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

import { KernelContext } from "@/kernel/KernelContext";
import type { ResolvedRuntimeContext } from "@/kernel/runtime/runtimeContext";
import type { KernelApi } from "@/kernel/types";
import {
  loadRecentFoldersFromStorage,
  saveRecentFolderToStorage,
} from "../runsAnalysisModel";
import { DirectoryBrowserDialog } from "./DirectoryBrowserDialog";

vi.mock("@/shared/ui/Dialog", () => ({
  Dialog: ({ children, open }: { children: ReactNode; open?: boolean }) =>
    open ? <div data-testid="dialog-root">{children}</div> : null,
  DialogContent: ({ children, ...props }: ComponentProps<"section">) => (
    <section {...props}>{children}</section>
  ),
  DialogDescription: (props: ComponentProps<"p">) => <p {...props} />,
  DialogFooter: (props: ComponentProps<"footer">) => <footer {...props} />,
  DialogHeader: (props: ComponentProps<"header">) => <header {...props} />,
  DialogTitle: (props: ComponentProps<"h2">) => <h2 {...props} />,
}));

function makeRuntimeContext(overrides: {
  readonly serverMode: "local" | "remote" | "remote-controlled" | "unknown";
  readonly hasTauriBridge: boolean;
  readonly isExplicitRemote: boolean;
  readonly isLoopbackApiBase: boolean;
  readonly isLoopbackWindowOrigin: boolean;
}): ResolvedRuntimeContext {
  return {
    serverMode: overrides.serverMode,
    isExplicitRemote: overrides.isExplicitRemote,
    isLoopbackApiBase: overrides.isLoopbackApiBase,
    isLoopbackWindowOrigin: overrides.isLoopbackWindowOrigin,
    hasTauriBridge: overrides.hasTauriBridge,
    hostname: overrides.isExplicitRemote ? "pcss-node" : "localhost",
    platformOs: "linux",
    pathSeparator: "/",
    dataRoot: "/data",
    extraDataRoots: [],
    browseRootLocked: overrides.isExplicitRemote,
    maxUploadBytes: 512 * 1024 * 1024,
    maxTextReadBytes: 2 * 1024 * 1024,
    staticUiEnabled: false,
    authRequired: overrides.isExplicitRemote,
    authenticated: true,
    authError: null,
    capabilities: {
      server_file_browser: true,
      server_project_io: true,
      session_files: true,
      multipart_upload: true,
      streaming_download: true,
    },
    status: "ready",
    error: null,
  };
}

function makeKernel(
  runtimeSnapshot: ResolvedRuntimeContext,
  baseUrl: string,
): KernelApi {
  return {
    api: {
      getBaseUrl: () => baseUrl,
      workspace: {
        list: vi.fn(async () => ({ items: [] })),
        roots: vi.fn(async () => ({ roots: [] })),
        add: vi.fn(),
        scan: vi.fn(),
      },
      fs: {
        roots: vi.fn(async () => ({ roots: [] })),
        browse: vi.fn(async () => ({
          path: "/data",
          parent: null,
          entries: [],
        })),
      },
    },
    runtimeContext: {
      getSnapshot: () => runtimeSnapshot,
      getServerSnapshot: () => runtimeSnapshot,
      subscribe: () => () => undefined,
      refresh: vi.fn(async () => runtimeSnapshot),
    },
  } as unknown as KernelApi;
}

describe("DirectoryBrowserDialog remote gating & per-backend recent folders", () => {
  let container: HTMLDivElement;
  let root: Root;
  const tauriInvokeMock = vi.fn(async () => "/laptop/local/folder");

  beforeEach(() => {
    localStorage.clear();
    tauriInvokeMock.mockClear();
    // Simulate running inside the Tauri desktop shell
    (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = {
      invoke: tauriInvokeMock,
    };
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => {
      root.unmount();
    });
    container.remove();
    delete (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__;
    localStorage.clear();
  });

  it("hides Native Picker and never invokes Tauri pick_output_directory in remote mode even inside Tauri", async () => {
    const remoteCtx = makeRuntimeContext({
      serverMode: "remote",
      hasTauriBridge: true,
      isExplicitRemote: true,
      isLoopbackApiBase: false,
      isLoopbackWindowOrigin: true,
    });
    const kernel = makeKernel(remoteCtx, "https://pcss.example.org:8443");

    await act(async () => {
      root.render(
        <KernelContext.Provider value={kernel}>
          <DirectoryBrowserDialog
            mode="single-run"
            open
            onOpenChange={() => undefined}
          />
        </KernelContext.Provider>,
      );
    });

    const buttons = Array.from(container.querySelectorAll("button"));
    const nativeBtn = buttons.find((b) =>
      b.textContent?.includes("Native Picker"),
    );
    expect(nativeBtn).toBeUndefined();
    expect(tauriInvokeMock).not.toHaveBeenCalled();
  });

  it("shows Native Picker only when canUseLocalDesktopFs is true (local + Tauri bridge)", async () => {
    const localCtx = makeRuntimeContext({
      serverMode: "local",
      hasTauriBridge: true,
      isExplicitRemote: false,
      isLoopbackApiBase: true,
      isLoopbackWindowOrigin: true,
    });
    const kernel = makeKernel(localCtx, "http://127.0.0.1:8765");

    await act(async () => {
      root.render(
        <KernelContext.Provider value={kernel}>
          <DirectoryBrowserDialog
            mode="single-run"
            open
            onOpenChange={() => undefined}
          />
        </KernelContext.Provider>,
      );
    });

    const buttons = Array.from(container.querySelectorAll("button"));
    const nativeBtn = buttons.find((b) =>
      b.textContent?.includes("Native Picker"),
    );
    expect(nativeBtn).toBeDefined();
  });

  it("scopes recent folders in localStorage by apiBaseUrl so remote paths never leak into local list", () => {
    saveRecentFolderToStorage(
      {
        path: "/scratch/pcss/run-01",
        label: "run-01",
        kind: "folder",
        openedAt: "2026-12-14T12:00:00Z",
      },
      undefined,
      "https://pcss.example.org:8443",
    );
    saveRecentFolderToStorage(
      {
        path: "/home/user/local-run",
        label: "local-run",
        kind: "folder",
        openedAt: "2026-12-14T12:00:00Z",
      },
      undefined,
      "http://127.0.0.1:8765",
    );

    const pcssRecents = loadRecentFoldersFromStorage(
      undefined,
      "https://pcss.example.org:8443",
    );
    const localRecents = loadRecentFoldersFromStorage(
      undefined,
      "http://127.0.0.1:8765",
    );

    expect(pcssRecents.map((item) => item.path)).toEqual([
      "/scratch/pcss/run-01",
    ]);
    expect(localRecents.map((item) => item.path)).toEqual([
      "/home/user/local-run",
    ]);
  });
});

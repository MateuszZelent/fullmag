// @vitest-environment jsdom
import { act, type ComponentProps, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

import { PendingFormRegistry } from "../authoring/PendingFormRegistry";
import { EventBus } from "../events/EventBus";
import type { KernelEventMap } from "../events/eventTypes";
import { KernelContext } from "../KernelContext";
import type { ResolvedRuntimeContext } from "../runtime/runtimeContext";
import {
  createServerFileBrowserBridge,
  type ServerFileBrowserRequest,
} from "../runtime/serverFileBrowserBridge";
import type { KernelApi } from "../types";
import { NewProblemDialog } from "./NewProblemDialog";

vi.mock("@/shared/ui/Dialog", () => ({
  Dialog: ({ children, open }: { children: ReactNode; open?: boolean }) =>
    open ? <div data-testid="dialog-root">{children}</div> : null,
  DialogClose: ({ children }: { children: ReactNode }) => <>{children}</>,
  DialogContent: ({ children, ...props }: ComponentProps<"section">) => (
    <section {...props}>{children}</section>
  ),
  DialogDescription: (props: ComponentProps<"p">) => <p {...props} />,
  DialogFooter: (props: ComponentProps<"footer">) => <footer {...props} />,
  DialogHeader: (props: ComponentProps<"header">) => <header {...props} />,
  DialogTitle: (props: ComponentProps<"h2">) => <h2 {...props} />,
}));

vi.mock("../resources/useOutputStorageDefaults", () => ({
  useOutputStorageDefaults: () => ({
    data: {
      output_parent: "/scratch/pcss/simulations",
      temp_parent: "/scratch/pcss/simulations/.tmp",
      data_format: "zarr" as const,
      cleanup: "on_success" as const,
      existing_output: "timestamp" as const,
      supported_formats: ["zarr"] as ("zarr" | "hdf5")[],
      hdf5_unavailable_reason: null,
    },
    status: "ready" as const,
    error: null,
    refetch: vi.fn(),
    revision: null,
  }),
}));

vi.mock("../resources/useSessionStatus", () => ({
  SESSION_STATUS_RESOURCE_KEY: "session:status",
  useSessionResourceIdentity: () => null,
}));

vi.mock("../resources/useSessionCollection", () => ({
  useSessionCollection: () => ({
    resource: {
      data: { schema_version: "1.0", sessions: [] },
      error: null,
      refetch: vi.fn(),
      revision: null,
      status: "ready" as const,
    },
    state: "ready" as const,
  }),
}));

vi.mock("@/shared/ui/Select", () => ({
  Select: ({ children }: { children: ReactNode }) => <>{children}</>,
  SelectTrigger: (props: ComponentProps<"button">) => (
    <button type="button" {...props} />
  ),
  SelectValue: () => null,
  SelectContent: () => null,
  SelectItem: ({ children }: { children: ReactNode }) => <span>{children}</span>,
}));

describe("NewProblemDialog server file browser directory selection", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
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
    vi.restoreAllMocks();
  });

  it("uses kernel.requestServerFileBrowser({ mode: 'select-dir' }) instead of Tauri pick_output_directory", async () => {
    const tauriInvoke = vi.fn(async () => "C:\\laptop\\should-never-be-sent");
    (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = {
      invoke: tauriInvoke,
    };

    const requests: ServerFileBrowserRequest[] = [];
    const bridge = createServerFileBrowserBridge();
    bridge.registerHost(async (req) => {
      requests.push(req);
      return {
        path: "/scratch/pcss/team-runs",
        name: "team-runs",
        kind: "dir",
      };
    });

    const remoteCtx: ResolvedRuntimeContext = {
      serverMode: "remote",
      isExplicitRemote: true,
      isLoopbackApiBase: false,
      isLoopbackWindowOrigin: true,
      hasTauriBridge: true,
      hostname: "pcss-node",
      platformOs: "linux",
      pathSeparator: "/",
      dataRoot: "/scratch/pcss",
      extraDataRoots: [],
      browseRootLocked: true,
      maxUploadBytes: 512 * 1024 * 1024,
      maxTextReadBytes: 2 * 1024 * 1024,
      staticUiEnabled: false,
      authRequired: true,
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

    const kernel = {
      api: {
        getBaseUrl: () => "https://pcss.example.org:8443",
        platform: {
          capabilities: vi.fn(async () => ({
            engines: [
              {
                backend: "fdm",
                device: "cpu",
                mode: "strict",
                precision: "double",
                public: true,
                runtime_family: "cpu-reference",
                runtime_version: "1.0",
                stability: "stable",
                status: "available",
                worker: "fdm-cpu",
              },
            ],
            profile_version: "2.0.0",
          })),
          gpus: vi.fn(async () => ({ gpus: [] })),
        },
        sessions: {
          create: vi.fn(),
        },
      },
      bus: new EventBus<KernelEventMap>(),
      pendingForms: new PendingFormRegistry(),
      resources: { invalidate: vi.fn() },
      runtimeContext: {
        getSnapshot: () => remoteCtx,
        getServerSnapshot: () => remoteCtx,
        subscribe: () => () => undefined,
        refresh: vi.fn(async () => remoteCtx),
      },
      hasServerFileBrowserHost: () => bridge.hasHost(),
      requestServerFileBrowser: (req: ServerFileBrowserRequest) =>
        bridge.request(req),
    } as unknown as KernelApi;

    await act(async () => {
      root.render(
        <KernelContext.Provider value={kernel}>
          <NewProblemDialog open onOpenChange={() => undefined} />
        </KernelContext.Provider>,
      );
      await Promise.resolve();
    });

    const browseButton = Array.from(container.querySelectorAll("button")).find(
      (b) => b.textContent?.trim() === "Browse…",
    );
    expect(browseButton).toBeDefined();

    await act(async () => {
      browseButton!.click();
      await Promise.resolve();
      await new Promise((resolve) => setTimeout(resolve, 10));
    });

    expect(requests).toEqual([
      expect.objectContaining({
        mode: "select-dir",
        allowCreateFolder: true,
      }),
    ]);
    expect(tauriInvoke).not.toHaveBeenCalled();

    const outputInput = container.querySelector(
      'input[value="/scratch/pcss/team-runs"]',
    );
    expect(outputInput).not.toBeNull();
  });
});

// @vitest-environment jsdom
import { act, type ComponentProps, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

import { GEOMETRY_LIFECYCLE_COMMANDS } from "@/kernel/authoring/geometryLifecycleCommandContributions";
import { importStlDialogPrompt } from "@/kernel/authoring/importStlDialogStore";
import type { CommandContext } from "@/kernel/commands/commandTypes";
import { KernelContext } from "@/kernel/KernelContext";
import {
  createServerFileBrowserBridge,
  type ServerFileBrowserRequest,
} from "@/kernel/runtime/serverFileBrowserBridge";
import type { KernelApi } from "@/kernel/types";
import { ImportStlDialog } from "./ImportStlDialog";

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

describe("ImportStlDialog & geometry.import-stl server/session flows", () => {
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
    vi.restoreAllMocks();
  });

  it("picks an STL from the server file browser and resolves a session-relative submission when inside session_dir", async () => {
    const requests: ServerFileBrowserRequest[] = [];
    const bridge = createServerFileBrowserBridge();
    bridge.registerHost(async (req) => {
      requests.push(req);
      return {
        path: "/sessions/s1/assets/ring.stl",
        name: "ring.stl",
        kind: "file",
      };
    });

    const kernel = {
      api: {
        sessionFiles: {
          list: vi.fn(async () => ({
            session_id: "s1",
            session_dir: "/sessions/s1",
            current_dir: "/sessions/s1",
            entries: [],
          })),
          upload: vi.fn(),
        },
      },
      hasServerFileBrowserHost: () => bridge.hasHost(),
      requestServerFileBrowser: (req: ServerFileBrowserRequest) =>
        bridge.request(req),
    } as unknown as KernelApi;

    const onSubmit = vi.fn();
    await act(async () => {
      root.render(
        <KernelContext.Provider value={kernel}>
          <ImportStlDialog
            open
            onCancel={vi.fn()}
            onSubmit={onSubmit}
          />
        </KernelContext.Provider>,
      );
    });

    const browseBtn = Array.from(container.querySelectorAll("button")).find(
      (b) => b.textContent?.includes("Browse…"),
    );
    expect(browseBtn).toBeDefined();

    await act(async () => {
      browseBtn!.click();
      await Promise.resolve();
    });

    expect(requests).toEqual([
      expect.objectContaining({
        mode: "open-file",
        extensions: [".stl"],
        allowUpload: true,
      }),
    ]);

    const importBtn = Array.from(container.querySelectorAll("button")).find(
      (b) => b.textContent?.trim() === "Import STL",
    );
    expect(importBtn).toBeDefined();

    await act(async () => {
      importBtn!.click();
      await Promise.resolve();
      await new Promise((resolve) => setTimeout(resolve, 10));
    });

    expect(onSubmit).toHaveBeenCalledWith({
      kind: "session-path",
      relativePath: "assets/ring.stl",
      units: "nm",
      scale: 1,
    });
  });

  it("uploads a local STL via multipart sessionFiles.upload and submits the resulting session path", async () => {
    const uploadMock = vi.fn(() => ({
      abort: vi.fn(),
      promise: Promise.resolve({
        uploaded: [
          {
            name: "waveguide.stl",
            relative_path: "assets/waveguide.stl",
            absolute_path: "/sessions/s1/assets/waveguide.stl",
            size_bytes: 128,
          },
        ],
      }),
    }));

    const kernel = {
      api: {
        sessionFiles: {
          upload: uploadMock,
        },
      },
      hasServerFileBrowserHost: () => false,
    } as unknown as KernelApi;

    const onSubmit = vi.fn();
    await act(async () => {
      root.render(
        <KernelContext.Provider value={kernel}>
          <ImportStlDialog
            open
            onCancel={vi.fn()}
            onSubmit={onSubmit}
          />
        </KernelContext.Provider>,
      );
    });

    const uploadTab = Array.from(container.querySelectorAll('button[role="tab"]')).find(
      (b) => b.textContent?.includes("Upload from Computer"),
    ) as HTMLButtonElement | undefined;
    expect(uploadTab).toBeDefined();

    await act(async () => {
      uploadTab!.click();
    });

    const fileInput = container.querySelector(
      '[data-testid="import-stl-file-input"]',
    ) as HTMLInputElement | null;
    expect(fileInput).not.toBeNull();

    const stlFile = new File(["solid demo\nendsolid demo\n"], "waveguide.stl", {
      type: "model/stl",
    });
    Object.defineProperty(fileInput!, "files", {
      configurable: true,
      value: [stlFile],
    });
    await act(async () => {
      fileInput!.dispatchEvent(new Event("change", { bubbles: true }));
    });

    const importBtn = Array.from(container.querySelectorAll("button")).find(
      (b) => b.textContent?.trim() === "Import STL",
    );
    await act(async () => {
      importBtn!.click();
      await Promise.resolve();
      await new Promise((resolve) => setTimeout(resolve, 10));
    });

    expect(uploadMock).toHaveBeenCalledWith(
      stlFile,
      expect.objectContaining({
        targetDir: "assets",
        conflictPolicy: "rename",
      }),
    );
    expect(onSubmit).toHaveBeenCalledWith({
      kind: "session-path",
      relativePath: "assets/waveguide.stl",
      units: "nm",
      scale: 1,
    });
  });

  it("opens ImportStlDialog when geometry.import-stl is invoked without input and imports via importFromSession", async () => {
    const digest = "b".repeat(64);
    const importFromSession = vi.fn(async () => ({
      relative_path: "assets/part.stl",
      absolute_path: "/sessions/s1/assets/part.stl",
      name: "part.stl",
      size_bytes: 256,
      sha256: digest,
      format: "stl",
      triangle_count: 12,
      bounds_min: [0, 0, 0],
      bounds_max: [1, 1, 1],
    }));
    const commitTransaction = vi.fn(async () => ({
      committed_scene: { objects: [{ object_id: "stl-1", name: "part" }], revision: 2 },
      scene_revision: 2,
      transaction_kind: "create_object",
    }));
    const api = {
      model: {
        scene: vi.fn(async () => ({ objects: [], revision: 1 })),
        commitTransaction,
      },
      persistence: {
        assets: {
          import: vi.fn(),
          importFromSession,
        },
      },
    } as unknown as CommandContext["api"];

    const store = importStlDialogPrompt(api!);
    const unmountHost = store.mount();

    try {
      const command = GEOMETRY_LIFECYCLE_COMMANDS.find(
        (entry) => entry.id === "geometry.import-stl",
      );
      expect(command).toBeDefined();

      const runPromise = command!.run({
        api,
        authoringHistory: { getGeneration: () => 1, record: vi.fn() },
        isCurrentSessionScope: () => true,
        resources: { invalidate: vi.fn() },
        selection: { get: vi.fn(() => null), set: vi.fn() },
        sessionScopeKey: "session-1",
        source: "ribbon",
      } as unknown as CommandContext);

      const pending = store.getSnapshot();
      expect(pending).not.toBeNull();
      store.settle(pending!, {
        kind: "session-path",
        relativePath: "assets/part.stl",
        units: "um",
        scale: 2,
      });

      const result = await runPromise;
      expect(result.status).toBe("completed");
      expect(importFromSession).toHaveBeenCalledWith(
        {
          relative_path: "assets/part.stl",
          target_realization: "geometry",
        },
        { sessionScopeKey: "session-1" },
      );
      expect(commitTransaction).toHaveBeenCalledWith(
        expect.objectContaining({
          geometry: expect.objectContaining({
            geometry_kind: "ImportedGeometry",
            geometry_params: expect.objectContaining({
              format: "stl",
              scale: 2e-6,
              source: "/sessions/s1/assets/part.stl",
            }),
            source_asset: expect.objectContaining({
              content_sha256: digest,
              archive_path: `project/assets/${digest}.stl`,
            }),
          }),
        }),
        { sessionScopeKey: "session-1" },
      );
    } finally {
      unmountHost();
    }
  });
});

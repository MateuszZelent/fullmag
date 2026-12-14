// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

import { WORKSPACE_ITEMS_PATH } from "@/kernel/api/apiPaths";
import { ControlRoomApi } from "@/kernel/api/ControlRoomApi";
import { KernelContext } from "@/kernel/KernelContext";
import type { ResolvedRuntimeContext } from "@/kernel/runtime/runtimeContext";
import {
  createServerFileBrowserBridge,
  type ServerFileBrowserRequest,
} from "@/kernel/runtime/serverFileBrowserBridge";
import type { KernelApi } from "@/kernel/types";
import { TooltipProvider } from "@/shared/ui/Tooltip";

import { entry } from "../model/__fixtures__/workspaceApi";
import { script } from "../model/__fixtures__/workspaceScripts";
import { readProjectArchiveAtPath } from "../model/recentIndexHost";
import { useWorkspaceScripts } from "../model/useWorkspaceScripts";
import { startScreenStore } from "../model/startScreenState";
import { startSettings } from "../model/startSettings";
import type { RecentIndexController } from "../model/useRecentIndex";
import type { WorkspaceArchivedResultsController } from "../model/useWorkspaceArchivedResults";
import type { WorkspaceResultsView, WorkspaceScriptsView } from "../model/workspaceSource";
import { ScriptInspector } from "../inspector/ScriptInspector";
import { ProjectThumb } from "../ui/ProjectThumb";
import { RecentProjects } from "./RecentProjects";

function makeRemoteRuntimeContext(authRequired = true): ResolvedRuntimeContext {
  return {
    serverMode: "remote",
    isExplicitRemote: true,
    isLoopbackApiBase: false,
    isLoopbackWindowOrigin: false,
    hasTauriBridge: false,
    hostname: "pcss",
    platformOs: "linux",
    pathSeparator: "/",
    dataRoot: "/scratch/pcss",
    extraDataRoots: [],
    browseRootLocked: true,
    maxUploadBytes: 512 * 1024 * 1024,
    maxTextReadBytes: 2 * 1024 * 1024,
    staticUiEnabled: true,
    authRequired,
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

describe("Start Screen remote file browser, authenticated thumbnails, and desktop gating", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    startScreenStore.resetForTests();
    startSettings.resetForTests();
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    if (root) {
      await act(async () => {
        root.unmount();
      });
    }
    container?.remove();
    startScreenStore.resetForTests();
    startSettings.resetForTests();
    delete (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__;
    vi.restoreAllMocks();
  });

  it("refuses Tauri open_project_archive_path when canUseLocalDesktopFs is false", async () => {
    const tauriInvoke = vi.fn();
    (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = {
      invoke: tauriInvoke,
    };

    const result = await readProjectArchiveAtPath("/scratch/pcss/proj.fms", {
      canUseLocalDesktopFs: false,
    });
    expect(result).toEqual({
      ok: false,
      reason: expect.stringContaining("local desktop"),
    });
    expect(tauriInvoke).not.toHaveBeenCalled();
  });

  it("renders Browse server… in RecentProjects Add by path form and fills path from ServerFileBrowser", async () => {
    const requests: ServerFileBrowserRequest[] = [];
    const bridge = createServerFileBrowserBridge();
    bridge.registerHost(async (req) => {
      requests.push(req);
      return {
        path: "/scratch/pcss/yig.fms",
        name: "yig.fms",
        kind: "file",
      };
    });
    const runtimeCtx = makeRemoteRuntimeContext();
    const fakeKernel = {
      api: {
        getBaseUrl: () => "https://pcss.example.org:8443",
        getAuthToken: () => "tok-1",
      },
      runtimeContext: {
        getSnapshot: () => runtimeCtx,
        getServerSnapshot: () => runtimeCtx,
        subscribe: () => () => undefined,
        refresh: vi.fn(async () => runtimeCtx),
      },
      hasServerFileBrowserHost: () => bridge.hasHost(),
      requestServerFileBrowser: (req: ServerFileBrowserRequest) =>
        bridge.request(req),
    } as unknown as KernelApi;

    const recent: RecentIndexController = {
      state: {
        kind: "ready",
        index: {
          formatVersion: 1,
          generatedAt: "t",
          entries: [entry({ projectId: "p1", name: "YIG waveguide", pinned: true })],
        },
      },
      rebuilding: false,
      announcement: "",
      refresh: vi.fn(async () => undefined),
      rebuild: vi.fn(async () => undefined),
      pin: vi.fn(async () => undefined),
      forget: vi.fn(async () => undefined),
    };
    const scripts: WorkspaceScriptsView = {
      state: { kind: "ready", items: [], outcome: { state: "ready" }, skipped: 0 },
      readOnly: false,
      announcement: "",
      refresh: vi.fn(async () => undefined),
      pin: vi.fn(async () => null),
      forget: vi.fn(async () => null),
      open: vi.fn(async () => null),
      reveal: vi.fn(async () => null),
      pickAndOpen: vi.fn(async () => ({ item: null, failure: null })),
      saveNew: vi.fn(async () => ({ kind: "cancelled" as const })),
      readText: vi.fn(async () => ({ text: "" })),
      desktopIdOf: () => null,
    };
    const results: WorkspaceResultsView = {
      state: { kind: "ready", items: [] },
      pin: vi.fn(async () => null),
      forget: vi.fn(async () => null),
    };
    const archivedResults: WorkspaceArchivedResultsController = {
      state: { kind: "unavailable", reason: "none" },
      restore: vi.fn(),
    };

    const onAddPath = vi.fn(async () => null);
    await act(async () => {
      root.render(
        <KernelContext.Provider value={fakeKernel}>
          <RecentProjects
            archivedResults={archivedResults}
            browseDisabledReason={null}
            canOpenScript
            onAddPath={onAddPath}
            onBrowse={vi.fn()}
            onOpen={vi.fn()}
            onOpenArchivedResult={vi.fn(async () => null)}
            onOpenResult={vi.fn(async () => null)}
            onOpenScript={vi.fn()}
            recent={recent}
            results={results}
            scripts={scripts}
          />
        </KernelContext.Provider>,
      );
    });

    const toggleAddBtn = Array.from(container.querySelectorAll("button")).find(
      (b) => b.textContent?.includes("Add file by path"),
    );
    expect(toggleAddBtn).toBeDefined();
    await act(async () => {
      toggleAddBtn!.click();
    });

    const browseBtn = Array.from(container.querySelectorAll("button")).find(
      (b) => b.textContent?.includes("Browse server"),
    );
    expect(browseBtn).toBeDefined();

    await act(async () => {
      browseBtn!.click();
      await Promise.resolve();
    });

    expect(requests).toHaveLength(1);
    expect(requests[0]?.mode).toBe("open-file");
    const pathInput = container.querySelector(
      ".fm-start-addpath__field input",
    ) as HTMLInputElement | null;
    expect(pathInput?.value).toBe("/scratch/pcss/yig.fms");
  });

  it("loads thumbnails through authenticated ControlRoomApi Bearer fetch when auth is active and revokes object URL on unmount", async () => {
    const capturedHeaders: Array<Headers> = [];
    const fetchImpl = vi.fn(async (_url: RequestInfo | URL, init?: RequestInit) => {
      capturedHeaders.push(new Headers(init?.headers));
      return new Response(new Uint8Array([137, 80, 78, 71]), {
        status: 200,
        headers: { "content-type": "image/png" },
      });
    });
    const api = new ControlRoomApi({
      baseUrl: "https://pcss.example.org:8443",
      authToken: "secret-bearer",
      fetchImpl: fetchImpl as unknown as typeof globalThis.fetch,
    });
    const createObjectURL = vi
      .spyOn(URL, "createObjectURL")
      .mockReturnValue("blob:https://pcss.example.org/thumb-1");
    const revokeObjectURL = vi
      .spyOn(URL, "revokeObjectURL")
      .mockImplementation(() => undefined);

    const runtimeCtx = makeRemoteRuntimeContext(true);
    const fakeKernel = {
      api,
      runtimeContext: {
        getSnapshot: () => runtimeCtx,
        getServerSnapshot: () => runtimeCtx,
        subscribe: () => () => undefined,
        refresh: vi.fn(async () => runtimeCtx),
      },
    } as unknown as KernelApi;

    await act(async () => {
      root.render(
        <KernelContext.Provider value={fakeKernel}>
          <ProjectThumb
            eager
            size="card"
            src={`https://pcss.example.org:8443${WORKSPACE_ITEMS_PATH}/wi-1/thumbnail`}
            status="ready"
          />
        </KernelContext.Provider>,
      );
      await Promise.resolve();
      await new Promise((resolve) => setTimeout(resolve, 15));
    });

    expect(fetchImpl).toHaveBeenCalledTimes(1);
    expect(capturedHeaders[0]?.get("authorization")).toBe("Bearer secret-bearer");
    expect(createObjectURL).toHaveBeenCalledTimes(1);
    const img = container.querySelector("img");
    expect(img?.getAttribute("src")).toBe(
      "blob:https://pcss.example.org/thumb-1",
    );

    await act(async () => {
      root.unmount();
    });
    expect(revokeObjectURL).toHaveBeenCalledWith(
      "blob:https://pcss.example.org/thumb-1",
    );
  });

  it("offers Create Project from Script in ScriptInspector when running remotely without a local desktop host", async () => {
    const runtimeCtx = makeRemoteRuntimeContext(true);
    const fakeKernel = {
      api: {
        getBaseUrl: () => "https://pcss.example.org:8443",
        getAuthToken: () => "tok-1",
      },
      runtimeContext: {
        getSnapshot: () => runtimeCtx,
        getServerSnapshot: () => runtimeCtx,
        subscribe: () => () => undefined,
        refresh: vi.fn(async () => runtimeCtx),
      },
      hasServerFileBrowserHost: () => true,
      requestServerFileBrowser: vi.fn(),
    } as unknown as KernelApi;

    const onCreateProjectFromScript = vi.fn(async () => null);
    const testItem = script({
      id: "wi-script-1",
      name: "sp4.py",
      path: "/scratch/pcss/sp4.py",
    });

    await act(async () => {
      root.render(
        <KernelContext.Provider value={fakeKernel}>
          <TooltipProvider>
            <ScriptInspector
              desktopId={null}
              detail={{ kind: "idle" }}
              item={testItem}
              onCreateProjectFromScript={onCreateProjectFromScript}
              onForget={vi.fn()}
              onOpen={vi.fn(async () => null)}
              onReadText={vi.fn(async () => ({ text: "import fullmag" }))}
              onReveal={vi.fn(async () => null)}
              onTogglePin={vi.fn(async () => null)}
              readOnly={false}
            />
          </TooltipProvider>
        </KernelContext.Provider>,
      );
    });

    const createBtn = container.querySelector(
      'button[data-action="create-project-from-script"]',
    ) as HTMLButtonElement | null;
    expect(createBtn).not.toBeNull();
    expect(createBtn?.disabled).toBe(false);
    expect(onCreateProjectFromScript).not.toHaveBeenCalled();
  });

  it("blocks all useWorkspaceScripts Tauri actions fail-closed when connected to a remote backend inside Tauri", async () => {
    const tauriInvoke = vi.fn();
    (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = {
      invoke: tauriInvoke,
    };
    const runtimeCtx: ResolvedRuntimeContext = {
      ...makeRemoteRuntimeContext(true),
      hasTauriBridge: true,
    };
    const fakeKernel = {
      api: {
        getBaseUrl: () => "https://pcss.example.org:8443",
        getAuthToken: () => "tok-1",
      },
      runtimeContext: {
        getSnapshot: () => runtimeCtx,
        getServerSnapshot: () => runtimeCtx,
        subscribe: () => () => undefined,
        refresh: vi.fn(async () => runtimeCtx),
      },
    } as unknown as KernelApi;

    let captured: ReturnType<typeof useWorkspaceScripts> | null = null;
    function Probe() {
      captured = useWorkspaceScripts();
      return null;
    }

    await act(async () => {
      root.render(
        <KernelContext.Provider value={fakeKernel}>
          <Probe />
        </KernelContext.Provider>,
      );
    });

    expect(captured).not.toBeNull();
    expect(captured!.state.kind).toBe("unavailable");
    expect(await captured!.reveal(1)).toContain("disabled");
    expect(await captured!.open(1)).toContain("disabled");
    expect(await captured!.pin(1, true)).toContain("disabled");
    expect(await captured!.forget(1)).toContain("disabled");
    expect((await captured!.pickAndOpen()).failure).toContain("disabled");
    expect(
      await captured!.saveNew({ suggestedName: "a.py", text: "pass" }),
    ).toEqual({
      kind: "failed",
      message: expect.stringContaining("disabled"),
    });
    expect(await captured!.readText(1)).toEqual({
      failure: expect.stringContaining("disabled"),
    });
    expect(tauriInvoke).not.toHaveBeenCalled();
  });
});

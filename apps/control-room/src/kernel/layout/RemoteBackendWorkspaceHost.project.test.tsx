// @vitest-environment jsdom
import { act, useEffect, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

import type { KernelApi } from "../types";
import { KernelContext } from "../KernelContext";
import {
  remoteBackends,
  useRemoteBackends,
  type RemoteBackendConnection,
} from "../remote/remoteBackends";
import type { ResolvedRuntimeContext } from "../runtime/runtimeContext";
import {
  createServerFileBrowserBridge,
  type ServerFileBrowserRequest,
  type ServerFileBrowserSelection,
} from "../runtime/serverFileBrowserBridge";
import { RemoteBackendWorkspaceHost } from "./RemoteBackendWorkspaceHost";

const hoisted = vi.hoisted(() => ({
  activeShellModes: [] as string[],
  openFromServerPath: vi.fn<
    (target: {
      readonly path?: string | null;
      readonly workspaceItemId?: string | null;
    }) => Promise<unknown>
  >(),
  sessionsCreate: vi.fn(),
  browserRequests: [] as ServerFileBrowserRequest[],
  nextBrowserSelection: null as ServerFileBrowserSelection | null,
  workspaceItems: [] as Array<{
    id: string;
    kind: "project" | "result" | "script";
    name: string;
    path: string;
    status: string;
  }>,
  runtimeSnapshot: {
    serverMode: "remote",
    isExplicitRemote: true,
    isLoopbackApiBase: false,
    isLoopbackWindowOrigin: false,
    hasTauriBridge: false,
    hostname: "pcss-node-01",
    platformOs: "linux",
    pathSeparator: "/" as const,
    dataRoot: "/scratch/pcss/fullmag",
    extraDataRoots: [],
    browseRootLocked: true,
    maxUploadBytes: 512 * 1024 * 1024,
    maxTextReadBytes: 2 * 1024 * 1024,
    staticUiEnabled: true,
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
  } satisfies ResolvedRuntimeContext,
}));

vi.mock("./WorkspaceShellClient", () => ({
  ActiveWorkspaceShell: function MockActiveWorkspaceShell({
    mode = "live-session",
  }: {
    readonly mode?: string;
  }) {
    useEffect(() => {
      hoisted.activeShellModes.push(mode);
    }, [mode]);
    return (
      <div data-mock-shell-mode={mode} data-testid="mock-active-workspace-shell">
        {mode}
      </div>
    );
  },
}));

vi.mock("../KernelProvider", () => ({
  KernelProvider: function MockKernelProvider({
    children,
  }: {
    readonly children: ReactNode;
  }) {
    const bridge = createServerFileBrowserBridge();
    bridge.registerHost(async (request) => {
      hoisted.browserRequests.push(request);
      return hoisted.nextBrowserSelection;
    });
    const fakeKernel = {
      api: {
        getBaseUrl: () => "https://pcss.example.org:8443",
        getAuthToken: () => "secret-token",
        setActiveSessionId: vi.fn(),
        subscribeActiveSessionId: vi.fn(() => () => undefined),
        sessions: {
          create: hoisted.sessionsCreate,
          delete: vi.fn(),
        },
        platform: {
          capabilities: vi.fn(async () => ({
            engines: [
              {
                backend: "fdm",
                device: "gpu",
                mode: "strict",
                precision: "double",
                public: true,
                runtime_family: "cuda",
                runtime_version: "12.4",
                stability: "stable",
                status: "available",
                worker: "fdm-gpu",
              },
            ],
            profile_version: "2.0.0",
          })),
        },
        workspace: {
          list: vi.fn(async () => ({
            items: hoisted.workspaceItems,
            outcome: { state: "ready" },
            skipped: 0,
            roots: [],
          })),
        },
      },
      diagnosticRecorder: {
        record: vi.fn(),
      },
      resources: {
        invalidate: vi.fn(),
        getRevision: () => 0,
        subscribe: () => () => undefined,
      },
      projectDocument: {
        getSnapshot: () => ({
          state: "idle",
          storageLocation: null,
          resource: null,
        }),
        openFromServerPath: hoisted.openFromServerPath,
      },
      runtimeContext: {
        getSnapshot: () => hoisted.runtimeSnapshot,
        getServerSnapshot: () => hoisted.runtimeSnapshot,
        subscribe: () => () => undefined,
        refresh: vi.fn(async () => hoisted.runtimeSnapshot),
      },
      hasServerFileBrowserHost: () => bridge.hasHost(),
      requestServerFileBrowser: (request: ServerFileBrowserRequest) =>
        bridge.request(request),
    } as unknown as KernelApi;

    return (
      <KernelContext.Provider value={fakeKernel}>
        {children}
      </KernelContext.Provider>
    );
  },
}));

vi.mock("../resources/useSessionCollection", () => ({
  useSessionCollection: () => ({
    state: "ready",
    resource: {
      status: "ready",
      data: { schema_version: "1.0", sessions: [] },
      error: null,
      refetch: vi.fn(),
    },
  }),
}));

vi.mock("../resources/useSessionStatus", () => ({
  useSessionBootstrapStatus: () => ({
    status: "idle",
    identity: null,
    refetch: vi.fn(),
  }),
}));

vi.mock("@/modules/start/public", () => ({
  useWorkspaceItems: () => ({
    state: {
      kind: "ready",
      list: {
        items: hoisted.workspaceItems,
        outcome: { state: "ready" },
        skipped: 0,
        roots: [],
      },
    },
    refresh: vi.fn(),
  }),
}));

function LiveHostHarness({ connectionId }: { readonly connectionId: string }) {
  const snapshot = useRemoteBackends();
  const conn = snapshot.connections.find((item) => item.id === connectionId);
  if (!conn) return null;
  return <RemoteBackendWorkspaceHost connection={conn} />;
}

async function flush(rounds = 4): Promise<void> {
  for (let i = 0; i < rounds; i += 1) {
    await act(async () => {
      await Promise.resolve();
      await new Promise((resolve) => setTimeout(resolve, 10));
    });
  }
}

describe("RemoteBackendWorkspaceHost 3-state sessionless project workspace", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    hoisted.activeShellModes = [];
    hoisted.browserRequests = [];
    hoisted.nextBrowserSelection = null;
    hoisted.openFromServerPath.mockReset().mockResolvedValue({
      project_id: "proj-1",
      name: "Remote Waveguide",
    });
    hoisted.sessionsCreate.mockReset();
    hoisted.workspaceItems = [
      {
        id: "wi-proj-1",
        kind: "project",
        name: "YIG Dispersion.fms",
        path: "/scratch/pcss/fullmag/projects/yig.fms",
        status: "ready",
      },
    ];
    remoteBackends.resetForTests();
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => {
      root.unmount();
    });
    container.remove();
    remoteBackends.resetForTests();
    vi.clearAllMocks();
  });

  function createRemoteConnection(): RemoteBackendConnection {
    return remoteBackends.connect({
      label: "PCSS Cluster",
      baseUrl: "https://pcss.example.org:8443",
      authToken: "secret-token",
    });
  }

  it("shows server context pill, opens a remote .fms into sessionless project-workspace via Open Project button, and creates ZERO sessions", async () => {
    const conn = createRemoteConnection();
    hoisted.nextBrowserSelection = {
      path: "/scratch/pcss/fullmag/projects/skyrmion.fms",
      name: "skyrmion.fms",
      kind: "file",
    };

    await act(async () => {
      root.render(<LiveHostHarness connectionId={conn.id} />);
    });
    await flush();

    // Server context pill displays server_mode and data_root
    const ctxPill = container.querySelector('[data-remote-server-context="ready"]');
    expect(ctxPill?.textContent).toContain("remote");
    expect(ctxPill?.textContent).toContain("/scratch/pcss/fullmag");

    // Click "Open Project (.fms)…"
    const openBtn = container.querySelector(
      'button[data-remote-action="open-project"]',
    ) as HTMLButtonElement | null;
    expect(openBtn).not.toBeNull();

    await act(async () => {
      openBtn!.click();
    });
    await flush();

    // Verify server browser was asked for .fms files
    expect(hoisted.browserRequests).toEqual([
      expect.objectContaining({
        mode: "open-file",
        extensions: [".fms"],
      }),
    ]);

    // Verify 3-state transition to sessionless project-workspace
    expect(hoisted.openFromServerPath).toHaveBeenCalledWith({
      path: "/scratch/pcss/fullmag/projects/skyrmion.fms",
      workspaceItemId: null,
    });
    const shell = container.querySelector(
      '[data-testid="mock-active-workspace-shell"]',
    );
    expect(shell?.getAttribute("data-mock-shell-mode")).toBe("project-readonly");
    expect(shell?.parentElement?.classList.contains("fm-workspace-shell")).toBe(true);
    expect(shell?.parentElement?.classList.contains("flex")).toBe(false);
    // ADR 0033 / 0039: Opening a project NEVER creates a session!
    expect(hoisted.sessionsCreate).not.toHaveBeenCalled();
  });

  it("opens a recent remote project from the lobby list into sessionless project-workspace with ZERO session creation", async () => {
    const conn = createRemoteConnection();

    await act(async () => {
      root.render(<LiveHostHarness connectionId={conn.id} />);
    });
    await flush();

    const recentSection = container.querySelector(
      '[data-remote-recent-workspace="true"]',
    );
    expect(recentSection?.textContent).toContain("YIG Dispersion.fms");

    const openRecentBtn = container.querySelector(
      'button[data-remote-open-project="wi-proj-1"]',
    ) as HTMLButtonElement | null;
    expect(openRecentBtn).not.toBeNull();

    await act(async () => {
      openRecentBtn!.click();
    });
    await flush();

    expect(hoisted.openFromServerPath).toHaveBeenCalledWith({
      path: "/scratch/pcss/fullmag/projects/yig.fms",
      workspaceItemId: "wi-proj-1",
    });
    expect(hoisted.activeShellModes).toContain("project-readonly");
    expect(hoisted.sessionsCreate).not.toHaveBeenCalled();
  });
});

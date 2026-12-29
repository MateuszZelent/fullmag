// @vitest-environment jsdom

import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";

import {
  SESSION_FILES_PATH,
  SESSIONS_PATH,
} from "@/kernel/api/apiPaths";
import type {
  SessionFileListResource,
  SessionFileUploadResponse,
  StreamingUploadHandle,
} from "@/kernel/api/apiTypes";
import { ControlRoomApiError } from "@/kernel/api/ControlRoomApi";
import { EventBus } from "@/kernel/events/EventBus";
import type { KernelEventMap } from "@/kernel/events/eventTypes";
import { KernelContext } from "@/kernel/KernelContext";
import { WorkspaceContentScopeProvider } from "@/kernel/layout/WorkspaceContentScope";
import { resourceRuntimeKeyForClientScope } from "@/kernel/resources/resourceClientScope";
import { ResourceInvalidationController } from "@/kernel/resources/ResourceInvalidationController";
import { sharedResourceRuntimeStore } from "@/kernel/resources/ResourceRuntimeStore";
import { SESSION_STATUS_RESOURCE_KEY } from "@/kernel/resources/useSessionStatus";
import {
  DEFAULT_SERVER_RUNTIME_CONTEXT,
  type ResolvedRuntimeContext,
} from "@/kernel/runtime/runtimeContext";
import type { KernelApi } from "@/kernel/types";
import { registerScriptEditorHostActions } from "@/modules/script-editor/public";
import { EXPLORER_TABS } from "../explorerTabs";
import { explorerManifest } from "../manifest";
import { explorerStore } from "../explorerStore";

import {
  buildSessionBreadcrumbs,
  resolveSessionFileWorkspaceAction,
  validateSessionUploadSize,
} from "./SessionFilesPanel.model";
import { SessionFilesPanel } from "./SessionFilesPanel";

function seedLiveSessionInStore(clientScope: string, sessionId = "sess-live-1") {
  sharedResourceRuntimeStore.updateData(
    resourceRuntimeKeyForClientScope(SESSIONS_PATH, clientScope),
    {
      schema_version: "2.0",
      sessions: [
        {
          current: true,
          name: "Live Session",
          session_id: sessionId,
          status: "awaiting_command",
        },
      ],
    },
    "seed-sessions",
  );
  sharedResourceRuntimeStore.updateData(
    resourceRuntimeKeyForClientScope(SESSION_STATUS_RESOURCE_KEY, clientScope),
    {
      domain: { discretization: "fdm" },
      resources: { mesh_revision: 1, scene_revision: 1 },
      session: {
        name: "Live Session",
        request_scope_epoch: "r1",
        session_epoch: "e1",
        session_id: sessionId,
      },
      solver: { state: "idle" },
    },
    1,
  );
}

function createMockKernel(options: {
  clientScope?: string;
  listResponse?: SessionFileListResource;
  uploadImpl?: (
    files: File | readonly File[],
    opts?: { conflictPolicy?: string; onProgress?: (e: { loaded: number; total: number | null; fraction: number | null }) => void },
  ) => StreamingUploadHandle<SessionFileUploadResponse>;
} = {}) {
  const clientScope = options.clientScope ?? `scope-${Math.random().toString(36).slice(2)}`;
  const bus = new EventBus<KernelEventMap>();
  const resources = new ResourceInvalidationController(bus);
  const list = vi.fn(
    async (): Promise<SessionFileListResource> =>
      options.listResponse ?? {
        current_rel_path: "",
        entries: [
          {
            absolute_path: "/scratch/sessions/sess-live-1/disk.stl",
            kind: "mesh",
            modified_unix_ms: 1700000000000,
            name: "disk.stl",
            readable: true,
            relative_path: "disk.stl",
            size_bytes: 4096,
            writable: true,
          },
        ],
        max_upload_bytes: 512 * 1024 * 1024,
        parent_rel_path: null,
        session_dir: "/scratch/sessions/sess-live-1",
        session_files_revision: 1,
        session_id: "sess-live-1",
        total_bytes: 4096,
      },
  );
  const upload = vi.fn(
    options.uploadImpl ??
      ((files) => {
        const first = Array.isArray(files) ? files[0]! : files;
        return {
          abort: vi.fn(),
          promise: Promise.resolve<SessionFileUploadResponse>({
            session_dir: "/scratch/sessions/sess-live-1",
            session_files_revision: 2,
            session_id: "sess-live-1",
            uploaded: [
              {
                absolute_path: `/scratch/sessions/sess-live-1/${first.name}`,
                kind: "mesh",
                name: first.name,
                relative_path: first.name,
                renamed_from: null,
                sha256: "abc",
                size_bytes: first.size,
              },
            ],
          }),
        };
      }),
  );
  const deleteEntry = vi.fn(async () => ({
    deleted_rel_path: "disk.stl",
    session_files_revision: 3,
    was_dir: false,
  }));
  const downloadToDevice = vi.fn(async () => ({
    byteLength: 4096,
    contentType: "application/octet-stream",
    fileName: "disk.stl",
  }));
  const requestServerFileBrowser = vi.fn(async () => null);

  const runtimeSnapshot: ResolvedRuntimeContext = {
    ...DEFAULT_SERVER_RUNTIME_CONTEXT,
    capabilities: {
      multipart_upload: true,
      server_file_browser: true,
      server_project_io: true,
      session_files: true,
      streaming_download: true,
    },
    maxUploadBytes: 512 * 1024 * 1024,
    serverMode: "remote",
    status: "ready",
  };

  const kernel = {
    api: {
      getActiveSessionId: () => "sess-live-1",
      getBaseUrl: () => "https://pcss.example.org",
      model: { bindScript: vi.fn() },
      resourceCacheScope: clientScope,
      sessionFiles: {
        deleteEntry,
        downloadToDevice,
        importAsset: vi.fn(),
        list,
        mkdir: vi.fn(),
        readText: vi.fn(),
        rename: vi.fn(),
        upload,
      },
      sessions: {
        current: {
          status: vi.fn(async () => ({
            domain: { discretization: "fdm" },
            resources: { mesh_revision: 1, scene_revision: 1 },
            session: {
              name: "Live Session",
              request_scope_epoch: "r1",
              session_epoch: "e1",
              session_id: "sess-live-1",
            },
            solver: { state: "idle" },
          })),
        },
        list: vi.fn(async () => ({
          schema_version: "2.0",
          sessions: [
            {
              current: true,
              name: "Live Session",
              session_id: "sess-live-1",
              status: "awaiting_command",
            },
          ],
        })),
      },
      subscribeActiveSessionId: () => () => undefined,
    },
    bus,
    commands: { execute: vi.fn() },
    diagnosticRecorder: { record: vi.fn() },
    requestServerFileBrowser,
    resources,
    runtimeContext: {
      getServerSnapshot: () => runtimeSnapshot,
      getSnapshot: () => runtimeSnapshot,
      subscribe: () => () => undefined,
    },
  } as unknown as KernelApi;

  return {
    clientScope,
    deleteEntry,
    downloadToDevice,
    kernel,
    list,
    requestServerFileBrowser,
    upload,
  };
}

async function flushMicrotasks() {
  for (let i = 0; i < 6; i += 1) {
    await Promise.resolve();
  }
  await new Promise((resolve) => setTimeout(resolve, 20));
  for (let i = 0; i < 6; i += 1) {
    await Promise.resolve();
  }
}

afterEach(() => {
  vi.restoreAllMocks();
  explorerStore.reset();
  document.body.innerHTML = "";
});

describe("SessionFilesPanel model & Explorer registration", () => {
  it("registers the session-files Explorer tab and explorer.open-session-files command", () => {
    const tab = EXPLORER_TABS.find((item) => item.id === "session-files");
    expect(tab).toBeDefined();
    expect(tab?.label).toBe("Files");

    const openCmd = explorerManifest.contributes?.commands?.find(
      (cmd) => cmd.id === "explorer.open-session-files",
    );
    expect(openCmd).toBeDefined();
    const setPanelVisible = vi.fn();
    openCmd?.run({
      layout: { setPanelVisible } as never,
      source: "palette",
    });
    expect(explorerStore.getSnapshot().activeTab).toBe("session-files");
    expect(setPanelVisible).toHaveBeenCalledWith("left", true);
  });

  it("builds relative breadcrumbs, validates upload size, and resolves workspace actions", () => {
    expect(buildSessionBreadcrumbs("inputs/meshes")).toEqual([
      { isCurrent: false, label: ".", relPath: "" },
      { isCurrent: false, label: "inputs", relPath: "inputs" },
      { isCurrent: true, label: "meshes", relPath: "inputs/meshes" },
    ]);
    expect(
      validateSessionUploadSize({ name: "huge.stl", size: 600 }, 500),
    ).toContain("exceeds the server upload limit");
    expect(
      resolveSessionFileWorkspaceAction({ kind: "mesh", name: "disk.stl" })?.kind,
    ).toBe("import-stl");
    expect(
      resolveSessionFileWorkspaceAction({ kind: "script", name: "study.py" })?.kind,
    ).toBe("bind-script");
    expect(
      resolveSessionFileWorkspaceAction({ kind: "project", name: "demo.fms" })?.kind,
    ).toBe("open-project");
    expect(
      resolveSessionFileWorkspaceAction({ kind: "field_state", name: "m0.ovf" })?.kind,
    ).toBe("load-field-state");
  });
});

describe("SessionFilesPanel UI & ADR 0039 invariants", () => {
  it("renders ADR 0039 EmptyState with zero /v2/sessions/current/files calls when no session is active", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const { kernel, list, requestServerFileBrowser } = createMockKernel();

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);

    await act(async () => {
      root.render(
        <KernelContext.Provider value={kernel}>
          <WorkspaceContentScopeProvider value="empty-session">
            <SessionFilesPanel kernel={kernel} />
          </WorkspaceContentScopeProvider>
        </KernelContext.Provider>,
      );
      await flushMicrotasks();
    });

    expect(list).not.toHaveBeenCalled();
    expect(
      container.querySelector('[data-sessionless="true"]'),
    ).not.toBeNull();
    expect(container.textContent).toContain("No active session");
    expect(container.querySelector('input[type="file"]')).toBeNull();

    const browseBtn = container.querySelector<HTMLButtonElement>("button");
    expect(browseBtn?.textContent).toContain("Browse Server Files");
    await act(async () => {
      browseBtn!.click();
    });
    expect(requestServerFileBrowser).toHaveBeenCalledWith(
      expect.objectContaining({ mode: "browse" }),
    );

    await act(async () => {
      root.unmount();
    });
  });

  it.each(["valid", "stale"])(
    "opens a complete session script for review without applying it (%s)",
    async (scenario) => {
      const listedSession = scenario === "stale" ? "stale-session" : "sess-live-1";
      (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
      const folder = `/scratch/sessions/${listedSession}`;
      const { kernel, clientScope } = createMockKernel({
        listResponse: {
          current_rel_path: "",
          entries: [{
            absolute_path: `${folder}/model.py`,
            kind: "script",
            modified_unix_ms: 1700000000000,
            name: "model.py",
            readable: true,
            relative_path: "model.py",
            size_bytes: 4096,
            writable: true,
          }],
          max_upload_bytes: 512 * 1024 * 1024,
          parent_rel_path: null,
          session_dir: folder,
          session_files_revision: 1,
          session_id: listedSession,
          total_bytes: 4096,
        },
      });
      const bindSessionScript = vi.fn(async () => ({ status: "completed" as const }));
      const unregister = registerScriptEditorHostActions({ bindSessionScript });
      seedLiveSessionInStore(clientScope);
      const container = document.createElement("div");
      document.body.appendChild(container);
      const root = createRoot(container);
      try {
        await act(async () => {
          root.render(
            <KernelContext.Provider value={kernel}>
              <WorkspaceContentScopeProvider value="live-session">
                <SessionFilesPanel kernel={kernel} />
              </WorkspaceContentScopeProvider>
            </KernelContext.Provider>,
          );
        });
        await act(flushMicrotasks);
        const bind = container.querySelector<HTMLButtonElement>('[aria-label="Bind script: model.py"]');
        expect(bind).not.toBeNull();
        await act(async () => { bind!.click(); });
        if (scenario === "valid") {
          expect(bindSessionScript).toHaveBeenCalledWith(
            expect.objectContaining({ absolute_path: `${folder}/model.py`, relative_path: "model.py" }),
            "sess-live-1",
            "session=sess-live-1&epoch=e1&request_scope_epoch=r1",
          );
        } else {
          expect(bindSessionScript).not.toHaveBeenCalled();
          expect(container.textContent).toContain("Refresh the session files");
        }
      } finally {
        await act(async () => { root.unmount(); });
        unregister();
      }
    },
  );

  it("handles streaming upload progress, abort, 409 file_exists conflict resolution, and AlertDialog delete", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const abortFirst = vi.fn();
    let rejectFirst!: (err: unknown) => void;
    let callCount = 0;

    const { clientScope, deleteEntry, kernel, upload } = createMockKernel({
      uploadImpl: (files, opts) => {
        callCount += 1;
        const file = Array.isArray(files) ? files[0]! : files;
        if (callCount === 1) {
          return {
            abort: abortFirst,
            promise: new Promise<SessionFileUploadResponse>((_, reject) => {
              rejectFirst = reject;
              opts?.onProgress?.({ fraction: 0.4, loaded: 40, total: 100 });
            }),
          };
        }
        return {
          abort: vi.fn(),
          promise: Promise.resolve<SessionFileUploadResponse>({
            session_dir: "/scratch/sessions/sess-live-1",
            session_files_revision: 4,
            session_id: "sess-live-1",
            uploaded: [
              {
                absolute_path: `/scratch/sessions/sess-live-1/disk-1.stl`,
                kind: "mesh",
                name: "disk-1.stl",
                relative_path: "disk-1.stl",
                renamed_from: file.name,
                sha256: "xyz",
                size_bytes: file.size,
              },
            ],
          }),
        };
      },
    });
    seedLiveSessionInStore(clientScope);

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);

    await act(async () => {
      root.render(
        <KernelContext.Provider value={kernel}>
          <WorkspaceContentScopeProvider value="live-session">
            <SessionFilesPanel kernel={kernel} />
          </WorkspaceContentScopeProvider>
        </KernelContext.Provider>,
      );
    });
    await act(async () => {
      await flushMicrotasks();
    });

    expect(container.textContent).toContain("disk.stl");

    // Trigger file upload via hidden <input type="file">
    const fileInput = container.querySelector<HTMLInputElement>('input[type="file"]');
    expect(fileInput).not.toBeNull();
    const uploadFile = new File([new Uint8Array(100)], "disk.stl");
    Object.defineProperty(fileInput!, "files", {
      configurable: true,
      value: [uploadFile],
    });

    await act(async () => {
      fileInput!.dispatchEvent(new Event("change", { bubbles: true }));
      await flushMicrotasks();
    });

    expect(upload).toHaveBeenCalledTimes(1);
    const queue = container.querySelector('[data-slot="session-files-upload-queue"]');
    expect(queue).not.toBeNull();
    expect(queue?.textContent).toContain("40 B / 100 B");

    // Simulate 409 file_exists conflict
    await act(async () => {
      rejectFirst(
        new ControlRoomApiError("File already exists", 409, "req-409", "file_exists"),
      );
      await flushMicrotasks();
    });

    expect(queue?.textContent).toContain("Already exists");
    const keepBothBtn = Array.from(queue?.querySelectorAll("button") ?? []).find(
      (btn) => btn.textContent?.includes("Keep both"),
    );
    expect(keepBothBtn).toBeDefined();

    await act(async () => {
      keepBothBtn!.click();
      await flushMicrotasks();
    });

    expect(upload).toHaveBeenCalledTimes(2);
    expect(upload.mock.calls[1]?.[1]).toMatchObject({
      conflictPolicy: "auto_rename",
    });

    // Delete existing file via AlertDialog confirmation
    const deleteBtn = container.querySelector<HTMLButtonElement>(
      'button[aria-label="Delete disk.stl"]',
    );
    expect(deleteBtn).not.toBeNull();
    await act(async () => {
      deleteBtn!.click();
      await flushMicrotasks();
    });

    const deleteAlert = document.body.querySelector(
      '[data-slot="session-files-delete-alert"]',
    );
    expect(deleteAlert).not.toBeNull();
    const confirmDeleteBtn = deleteAlert?.querySelector<HTMLButtonElement>(
      '[data-slot="alert-dialog-action"]',
    );
    await act(async () => {
      confirmDeleteBtn!.click();
      await flushMicrotasks();
    });

    expect(deleteEntry).toHaveBeenCalledWith("disk.stl", false);
    expect(SESSION_FILES_PATH).toBe("/v2/sessions/current/files");

    await act(async () => {
      root.unmount();
    });
  });

  it("aborts an in-flight upload when the queue Cancel button is clicked", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const abortFn = vi.fn();
    let rejectUpload!: (err: unknown) => void;

    const { clientScope, kernel } = createMockKernel({
      uploadImpl: (_files, opts) => ({
        abort: () => {
          abortFn();
          rejectUpload(new DOMException("Aborted", "AbortError"));
        },
        promise: new Promise<SessionFileUploadResponse>((_, reject) => {
          rejectUpload = reject;
          opts?.onProgress?.({ fraction: 0.25, loaded: 25, total: 100 });
        }),
      }),
    });
    seedLiveSessionInStore(clientScope);

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);

    await act(async () => {
      root.render(
        <KernelContext.Provider value={kernel}>
          <WorkspaceContentScopeProvider value="live-session">
            <SessionFilesPanel kernel={kernel} />
          </WorkspaceContentScopeProvider>
        </KernelContext.Provider>,
      );
    });
    await act(async () => {
      await flushMicrotasks();
    });

    const fileInput = container.querySelector<HTMLInputElement>('input[type="file"]');
    const uploadFile = new File([new Uint8Array(100)], "huge.ovf");
    Object.defineProperty(fileInput!, "files", {
      configurable: true,
      value: [uploadFile],
    });

    await act(async () => {
      fileInput!.dispatchEvent(new Event("change", { bubbles: true }));
      await flushMicrotasks();
    });

    const cancelBtn = container.querySelector<HTMLButtonElement>(
      'button[aria-label="Cancel upload of huge.ovf"]',
    );
    expect(cancelBtn).not.toBeNull();

    await act(async () => {
      cancelBtn!.click();
      await flushMicrotasks();
    });

    expect(abortFn).toHaveBeenCalledOnce();
    expect(container.textContent).toContain("Cancelled");

    await act(async () => {
      root.unmount();
    });
  });
});

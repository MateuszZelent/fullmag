import { afterEach, describe, expect, it, vi } from "vitest";

import { toast } from "@/shared/ui/toastStore";
import type {
  ProjectServerSaveResource,
  ServerProjectDocumentResource,
} from "../api/apiTypes";
import {
  ControlRoomApiError,
  isSessionArchiveRequiresImportError,
} from "../api/ControlRoomApi";
import type { KernelApi } from "../types";
import {
  ProjectDocumentController,
  pickProjectArchive,
} from "./ProjectDocumentController";
import { openAndActivateServerProject } from "./ScriptProjectActivation";

function serverProjectDoc(
  overrides: Partial<ServerProjectDocumentResource> = {},
): ServerProjectDocumentResource {
  return {
    archive_base64: null,
    authoring_scene_document: {
      version: "scene.v2",
      study: {
        requested_backend: "fdm",
        requested_device: "auto",
        requested_precision: "single",
      },
    },
    dirty: false,
    embedded_script_source: "import fullmag as fm\n",
    migration: {
      can_write: true,
      migrated: false,
      preserved_paths: [],
      source_schema: "fullmag.project.v1",
      target_schema: "fullmag.project.v1",
      warnings: [],
    },
    mode: "read_write",
    name: "Remote Spin Wave",
    persisted_revision: 3,
    project_id: "proj-remote-1",
    read_only_reason: null,
    revision: 3,
    schema_version: "fullmag.project.v1",
    server_path: "/scratch/projects/spin-wave.fms",
    size_bytes: 1_048_576,
    source_hash: "sha256:rev3",
    workspace_item_id: "ws-42",
    ...overrides,
  };
}

function saveReceipt(
  overrides: Partial<ProjectServerSaveResource> = {},
): ProjectServerSaveResource {
  return {
    durability: {
      data_file_synced: true,
      kind: "atomic_rename_fsync",
      parent_directory_synced: true,
      power_loss_qualified: true,
    },
    previous_project_id: null,
    project_id: "proj-remote-1",
    revision: 4,
    save_as: false,
    server_path: "/scratch/projects/spin-wave.fms",
    size_bytes: 1_050_000,
    source_hash: "sha256:rev4",
    workspace_item_id: "ws-42",
    ...overrides,
  };
}

function createServerApiMock() {
  const openPath = vi.fn(async () => serverProjectDoc());
  const saveToServer = vi.fn(async () => saveReceipt());
  const recordOutcomeOnServer = vi.fn(async () =>
    saveReceipt({ revision: 5, source_hash: "sha256:rev5" }),
  );
  const authoringUpdate = vi.fn(async () => {
    throw new Error("authoringUpdate should not be called for server projects");
  });

  return {
    authoringUpdate,
    openPath,
    recordOutcomeOnServer,
    saveToServer,
    api: {
      persistence: {
        projects: {
          authoringUpdate,
          create: vi.fn(),
          fromScript: vi.fn(),
          open: vi.fn(),
          openPath,
          recordOutcomeOnServer,
          saveToServer,
        },
      },
    },
  };
}

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("ProjectDocumentController server-backed lifecycle", () => {
  it("opens from server path without archive_base64, stays saveable, skips /authoring round-trip, and saves via HTTP without calling Tauri", async () => {
    const tauriInvoke = vi.fn();
    vi.stubGlobal("window", { __TAURI__: { core: { invoke: tauriInvoke } } });

    const mock = createServerApiMock();
    const controller = new ProjectDocumentController(mock.api, {
      canUseLocalDesktopFs: () => false,
    });
    controller.setAppliedSourceProvider(() => "study = fm.study('updated')\n");

    const opened = await controller.openFromServerPath({
      path: "/scratch/projects/spin-wave.fms",
    });

    expect(mock.openPath).toHaveBeenCalledWith({
      include_archive_base64: false,
      path: "/scratch/projects/spin-wave.fms",
    });
    expect(opened.archive_base64).toBeNull();
    expect(controller.canSave()).toBe(true);
    expect(controller.getSnapshot()).toMatchObject({
      fileName: "spin-wave.fms",
      hostPath: null,
      state: "ready",
      storageLocation: {
        kind: "server",
        path: "/scratch/projects/spin-wave.fms",
        workspaceItemId: "ws-42",
      },
    });

    const nextScene = {
      version: "scene.v2",
      study: {
        requested_backend: "fdm",
        requested_device: "gpu",
        requested_precision: "single",
      },
    };
    const synced = await controller.synchronizeAuthoring(nextScene);
    expect(mock.authoringUpdate).not.toHaveBeenCalled();
    expect(synced.dirty).toBe(true);

    await controller.save();
    expect(tauriInvoke).not.toHaveBeenCalled();
    expect(mock.saveToServer).toHaveBeenCalledWith(
      expect.objectContaining({
        applied_source: "study = fm.study('updated')\n",
        expected_project_id: "proj-remote-1",
        expected_revision: 3,
        overwrite: false,
        save_as: false,
        scene_document: nextScene,
        source_path: "/scratch/projects/spin-wave.fms",
        target_path: "/scratch/projects/spin-wave.fms",
      }),
    );
    expect(controller.getSnapshot()).toMatchObject({
      hostPath: null,
      resource: expect.objectContaining({
        archive_base64: null,
        dirty: false,
        persisted_revision: 4,
        revision: 4,
      }),
      state: "ready",
      storageLocation: {
        kind: "server",
        path: "/scratch/projects/spin-wave.fms",
        workspaceItemId: "ws-42",
      },
    });
  });

  it("rebinds authoring session to the minted project_id after Save As so follow-up in-place Save works", async () => {
    const mock = createServerApiMock();
    mock.saveToServer
      .mockResolvedValueOnce(
        saveReceipt({
          previous_project_id: "proj-remote-1",
          project_id: "proj-remote-copy",
          revision: 1,
          save_as: true,
          server_path: "/scratch/projects/spin-wave-copy.fms",
          workspace_item_id: "ws-99",
        }),
      )
      .mockResolvedValueOnce(
        saveReceipt({
          project_id: "proj-remote-copy",
          revision: 2,
          save_as: false,
          server_path: "/scratch/projects/spin-wave-copy.fms",
          workspace_item_id: "ws-99",
        }),
      );

    const controller = new ProjectDocumentController(mock.api, {
      canUseLocalDesktopFs: () => false,
    });
    await controller.openFromServerPath({ path: "/scratch/projects/spin-wave.fms" });

    const readSceneDocument = vi.fn(async () => ({
      version: "scene.v2",
      study: { requested_backend: "fdm", requested_device: "cpu", requested_precision: "double" },
    }));
    controller.bindAuthoringSession({
      projectId: "proj-remote-1",
      readSceneDocument,
      verifyCurrent: async () => undefined,
    });

    await controller.saveToServer({
      overwrite: true,
      saveAs: true,
      targetPath: "/scratch/projects/spin-wave-copy.fms",
    });
    expect(controller.getSnapshot().resource?.project_id).toBe("proj-remote-copy");
    expect(controller.getSnapshot().storageLocation).toEqual({
      kind: "server",
      path: "/scratch/projects/spin-wave-copy.fms",
      workspaceItemId: "ws-99",
    });

    await controller.save();
    expect(mock.saveToServer).toHaveBeenLastCalledWith(
      expect.objectContaining({
        expected_project_id: "proj-remote-copy",
        expected_revision: 1,
        save_as: false,
        source_path: "/scratch/projects/spin-wave-copy.fms",
        target_path: "/scratch/projects/spin-wave-copy.fms",
      }),
    );
  });

  it("captures the current analysis at each Save and preserves existing scene selection", async () => {
    const mock = createServerApiMock();
    let view = "trajectory";
    const controller = new ProjectDocumentController(mock.api, {
      captureWorkspace: () => ({ skyrmion: { view } }),
    });
    await controller.openFromServerPath({ path: "/scratch/projects/spin-wave.fms" });
    const scene = { version: "scene.v2", editor: { selected_object_id: "track" } };
    controller.bindAuthoringSession({
      projectId: "proj-remote-1",
      readSceneDocument: async () => scene,
      verifyCurrent: async () => undefined,
    });
    for (view of ["trajectory", "energy"]) {
      await controller.save();
      expect(mock.saveToServer).toHaveBeenLastCalledWith(expect.objectContaining({
        scene_document: { version: "scene.v2", editor: {
          selected_object_id: "track", workspace_ui: { skyrmion: { view } },
        } },
      }));
    }
    expect(scene.editor).toEqual({ selected_object_id: "track" });
  });

  it("queues run outcomes while dirty and flushes via POST /v2/persistence/projects/record-outcome after server save", async () => {
    const tauriInvoke = vi.fn();
    vi.stubGlobal("window", { __TAURI__: { core: { invoke: tauriInvoke } } });

    const mock = createServerApiMock();
    const controller = new ProjectDocumentController(mock.api, {
      canUseLocalDesktopFs: () => false,
    });
    await controller.openFromServerPath({ path: "/scratch/projects/spin-wave.fms" });
    await controller.synchronizeAuthoring({
      version: "scene.v2",
      study: { requested_backend: "fdm", requested_device: "cpu", requested_precision: "double" },
    });

    const run = {
      run_id: "run-7",
      started_at: "2026-12-14T12:00:00Z",
      status: "completed" as const,
    };
    const preview = { colouring: "mz", png_base64: "iVBORw0KGgo=" };

    await expect(controller.recordRunOutcome(run, preview)).resolves.toBe("queued");
    expect(mock.recordOutcomeOnServer).not.toHaveBeenCalled();

    await controller.saveToServer();
    expect(tauriInvoke).not.toHaveBeenCalled();
    expect(mock.recordOutcomeOnServer).toHaveBeenCalledWith({
      expected_project_id: "proj-remote-1",
      expected_revision: 4,
      path: "/scratch/projects/spin-wave.fms",
      preview,
      run_entry: run,
    });
    expect(controller.getSnapshot().resource?.revision).toBe(5);
  });

  it("propagates structured 422 session_archive_requires_import with staged_import_token", async () => {
    const mock = createServerApiMock();
    const importRequiredError = new ControlRoomApiError(
      "Archive is a pure session archive; import it as a session instead.",
      422,
      "req-422",
      "session_archive_requires_import",
      {
        archive_kind: "session",
        code: "session_archive_requires_import",
        error: "session_archive_requires_import",
        message: "Archive is a pure session archive.",
        server_path: "/scratch/sessions/saved.fms",
        staged_import_token: "tok-abc-123",
      },
    );
    mock.openPath.mockRejectedValueOnce(importRequiredError);

    const controller = new ProjectDocumentController(mock.api, {
      canUseLocalDesktopFs: () => false,
    });

    let caught: unknown = null;
    try {
      await controller.openFromServerPath({ path: "/scratch/sessions/saved.fms" });
    } catch (error) {
      caught = error;
    }

    expect(isSessionArchiveRequiresImportError(caught)).toBe(true);
    if (isSessionArchiveRequiresImportError(caught)) {
      expect(caught.details.staged_import_token).toBe("tok-abc-123");
      expect(caught.details.server_path).toBe("/scratch/sessions/saved.fms");
    }
  });

  it("never invokes Tauri open_project_archive_dialog when canUseLocalDesktopFs is false", async () => {
    const tauriInvoke = vi.fn();
    vi.stubGlobal("window", { __TAURI__: { core: { invoke: tauriInvoke } } });
    const fakeInput = {
      accept: "",
      addEventListener: vi.fn((event: string, listener: () => void) => {
        if (event === "cancel") {
          queueMicrotask(listener);
        }
      }),
      click: vi.fn(),
      remove: vi.fn(),
      setAttribute: vi.fn(),
      style: { left: "", position: "" },
      type: "",
    };
    vi.stubGlobal("document", {
      body: { appendChild: vi.fn() },
      createElement: vi.fn(() => fakeInput),
    });

    const picked = await pickProjectArchive({ canUseLocalDesktopFs: false });
    expect(picked).toBeNull();
    expect(tauriInvoke).not.toHaveBeenCalled();
    expect(fakeInput.click).toHaveBeenCalledOnce();
  });

  it("falls back to server outputStorageDefaults with a warning when a server project carries incompatible OS output paths", async () => {
    const warningSpy = vi.spyOn(toast, "warning").mockReturnValue("toast-1");
    let created = false;
    const windowsScene = {
      version: "scene.v2",
      study: {
        requested_backend: "fdm",
        requested_device: "cpu",
        requested_precision: "double",
        output_storage: {
          output_dir: "C:\\Users\\alice\\sims\\out\\results.zarr",
          temp_dir: "C:\\Users\\alice\\sims\\tmp",
          data_format: "zarr",
          cleanup: "on_success",
          existing_output: "timestamp",
        },
      },
    };
    const mock = createServerApiMock();
    mock.openPath.mockResolvedValueOnce(
      serverProjectDoc({ authoring_scene_document: windowsScene }),
    );
    const createSession = vi.fn(async () => {
      created = true;
      return { session_id: "remote-sess-1" };
    });
    const commitTransaction = vi.fn(async () => ({
      scene_revision: 1,
      transaction_kind: "replace_scene",
    }));
    const outputStorageDefaults = vi.fn(async () => ({
      cleanup: "on_success" as const,
      data_format: "zarr" as const,
      existing_output: "timestamp" as const,
      output_parent: "/scratch/users/alice/runs",
      supported_formats: ["zarr"],
      temp_parent: "/scratch/users/alice/tmp",
    }));

    const api = {
      ...mock.api,
      resourceCacheScope: "remote-scope",
      model: {
        commitTransaction,
        scene: vi.fn(async () => ({ revision: 0 })),
      },
      platform: {
        outputStorageDefaults,
      },
      sessions: {
        create: createSession,
        current: {
          status: vi.fn(async () => ({
            session: {
              request_scope_epoch: "incarnation-1",
              session_epoch: "epoch-1",
              session_id: "remote-sess-1",
            },
          })),
        },
        list: vi.fn(async () => ({
          sessions: created
            ? [{ current: true, session_id: "remote-sess-1" }]
            : [],
        })),
      },
    } as unknown as KernelApi["api"];

    const controller = new ProjectDocumentController(api, {
      canUseLocalDesktopFs: () => false,
    });
    const runtimeContext = {
      getSnapshot: () => ({
        pathSeparator: "/" as const,
        platformOs: "linux",
      }),
    } as unknown as KernelApi["runtimeContext"];

    await openAndActivateServerProject(
      {
        api,
        authoringHistory: { clear: vi.fn() } as unknown as KernelApi["authoringHistory"],
        pendingForms: {
          clear: vi.fn(),
          prepareTransition: vi.fn(async () => ({
            assertCurrent: vi.fn(),
            release: vi.fn(),
          })),
        } as unknown as KernelApi["pendingForms"],
        projectDocument: controller,
        resources: {
          invalidate: vi.fn(),
          invalidatePrefix: vi.fn(),
        } as unknown as KernelApi["resources"],
        runtimeContext,
      },
      { path: "/scratch/projects/spin-wave.fms" },
    );

    expect(outputStorageDefaults).toHaveBeenCalledOnce();
    expect(createSession).toHaveBeenCalledWith(
      expect.objectContaining({
        output_storage: expect.objectContaining({
          output_dir: expect.stringMatching(/^\/scratch\/users\/alice\/runs\//),
          temp_dir: "/scratch/users/alice/tmp",
        }),
      }),
    );
    expect(warningSpy).toHaveBeenCalledWith(
      "Output storage adjusted for server",
      expect.stringContaining("different OS"),
    );
  });
});

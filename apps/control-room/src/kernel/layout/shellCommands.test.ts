import { describe, expect, it, vi } from "vitest";

import { ControlRoomApiError } from "../api/ControlRoomApi";
import { CommandRegistry } from "../commands/CommandRegistry";
import type { CommandContext } from "../commands/commandTypes";
import { PendingFormRegistry } from "../authoring/PendingFormRegistry";
import { EventBus } from "../events/EventBus";
import type { KernelEventMap } from "../events/eventTypes";
import { ModuleRegistry } from "../module/ModuleRegistry";
import { EMPTY_SELECTION, type Selection } from "../selection/selectionTypes";
import type { AuthoringHistoryWorkspaceTransition } from "../authoring/AuthoringHistoryController";

import { LayoutController } from "./LayoutController";
import { SHELL_COMMANDS } from "./shellCommands";

describe("SHELL_COMMANDS", () => {
  const projectResource = {
    name: "Demo project",
    mode: { kind: "read_write" as const },
  };

  it("registers a real focus command for explorer context menus", () => {
    const command = SHELL_COMMANDS.find(
      (candidate) => candidate.id === "workspace.focus-selection",
    );
    const setActiveTab = vi.fn();
    const setFocusedSlot = vi.fn();

    expect(command).toBeDefined();
    expect(command?.group).not.toBe("workspace-placeholder");

    const result = command?.run({
      layout: { setActiveTab, setFocusedSlot } as unknown as CommandContext["layout"],
      source: "test",
    });

    expect(result).toEqual({ status: "completed" });
    expect(setActiveTab).toHaveBeenCalledWith("view");
    expect(setFocusedSlot).toHaveBeenCalledWith("viewport-main");
  });

  it("uses the shared panel command when the Inspector header hides the panel", () => {
    const command = SHELL_COMMANDS.find(
      (candidate) => candidate.id === "panels:inspector:toggle",
    );
    const togglePanel = vi.fn();

    expect(command).toBeDefined();
    const result = command?.run({
      layout: { togglePanel } as unknown as CommandContext["layout"],
      source: "inspector",
    });

    expect(result).toEqual({ status: "completed" });
    expect(togglePanel).toHaveBeenCalledWith("right");
  });

  it("restores authoring selection through the shared Undo command", async () => {
    const nodeId = "model:object:magnet";
    const previousSelection: Selection = {
      kind: "object.root",
      label: "magnet",
      moduleSource: "geometry-authoring",
      nodeId,
      objectId: "magnet",
      ref: {
        kind: "object.root",
        nodeId,
        objectId: "magnet",
        type: "scene-object",
        visualizationTargetId: "object:magnet",
      },
    };
    const transition: AuthoringHistoryWorkspaceTransition = {
      expected: { selection: EMPTY_SELECTION },
      restore: { selection: previousSelection },
      scene: { objects: [{ object_id: "magnet" }] } as never,
    };
    const undo = vi.fn(async (
      _scope: string | null | undefined,
      onWorkspaceRestored: ((value: AuthoringHistoryWorkspaceTransition) => void) | undefined,
    ) => {
      onWorkspaceRestored?.(transition);
      return { message: "Undid Delete magnet.", status: "completed" as const };
    });
    const selection = {
      clear: vi.fn(),
      get: () => EMPTY_SELECTION,
      set: vi.fn(),
    };
    const setFocusedSlot = vi.fn();
    const command = SHELL_COMMANDS.find((candidate) => candidate.id === "workspace.undo");

    await expect(command?.run({
      authoringHistory: { undo } as unknown as CommandContext["authoringHistory"],
      layout: { get: () => ({ focusedSlot: "panel-right" }), setFocusedSlot } as never,
      selection: selection as unknown as CommandContext["selection"],
      sessionScopeKey: "session=test&epoch=1",
      source: "shortcut",
    })).resolves.toMatchObject({ status: "completed" });

    expect(undo).toHaveBeenCalledWith("session=test&epoch=1", expect.any(Function));
    expect(selection.set).toHaveBeenCalledWith({
      kind: previousSelection.kind,
      label: previousSelection.label,
      nodeId: previousSelection.nodeId,
      objectId: previousSelection.objectId,
      ref: previousSelection.ref,
    }, "authoring-history");
    expect(setFocusedSlot).not.toHaveBeenCalled();
  });

  it("saves a canonical copy through the model API", async () => {
    const command = SHELL_COMMANDS.find(
      (candidate) => candidate.id === "workspace.export-python",
    );
    const syncAuthoringScript = vi.fn(async () => ({
      bytes_written: 81,
      entrypoint_kind: "flat_workspace",
      script_path: "/tmp/example.py",
      source_kind: "canonical",
      source_script_modified: true,
      written: true,
      written_to: "script",
      source:
        'study.stages.tableautosave("auto")\nstudy.stages.autosave("m", every="auto")\n',
      scene_revision: 4,
      fidelity: "not_checked",
    }));
    const authoringScript = vi.fn();

    expect(command).toBeDefined();
    expect(command?.group).not.toBe("workspace-placeholder");

    const result = await command?.run({
      api: {
        model: { authoringScript, syncAuthoringScript },
      } as unknown as CommandContext["api"],
      source: "test",
    });

    // Without a session scope there are no request options.
    expect(syncAuthoringScript).toHaveBeenCalledWith({}, undefined);
    // The sync response carries the source; no second GET mixes revisions.
    expect(authoringScript).not.toHaveBeenCalled();
    expect(result).toEqual({
      message:
        "Canonical Python saved from /tmp/example.py. Scene revision 4. Round-trip fidelity: not checked.",
      status: "completed",
    });
  });

  it("keeps the command id but labels it as a canonical copy that never touches a user script", async () => {
    const command = SHELL_COMMANDS.find(
      (candidate) => candidate.id === "workspace.export-python",
    );
    expect(command?.title).toBe("Save canonical copy as…");
    const syncAuthoringScript = vi.fn(async () => ({
      bytes_written: 81,
      entrypoint_kind: "flat_workspace",
      managed_copy_path: "/state/exports/model.canonical.py",
      script_path: "/state/exports/model.canonical.py",
      source_kind: "canonical",
      source_script_modified: false,
      written: true,
      written_to: "export_copy",
      source: "study = fm.study('x')",
      fidelity: "not_checked",
    }));
    const authoringScript = vi.fn();

    const result = await command?.run({
      api: {
        model: { authoringScript, syncAuthoringScript },
      } as unknown as CommandContext["api"],
      source: "test",
    });

    expect(result?.status).toBe("completed");
    expect(result?.message).toContain("your script was not modified");
    expect(result?.message).toContain("/state/exports/model.canonical.py");
  });

  it("connects New/Open/Save to the shared project document controller", async () => {
    const create = vi.fn(async () => projectResource);
    const open = vi.fn(async () => projectResource);
    const save = vi.fn();
    const projectDocument = {
      canSave: () => true,
      getSnapshot: () => ({ state: "empty", resource: null }),
      create,
      open,
      save,
    } as unknown as CommandContext["projectDocument"];

    const newProject = SHELL_COMMANDS.find(
      (candidate) => candidate.id === "workspace.new-project",
    );
    const openProject = SHELL_COMMANDS.find(
      (candidate) => candidate.id === "workspace.open-project",
    );
    const saveProject = SHELL_COMMANDS.find(
      (candidate) => candidate.id === "workspace.save-project",
    );
    const closeProject = SHELL_COMMANDS.find(
      (candidate) => candidate.id === "workspace.close-project",
    );

    await expect(
      newProject?.run({ projectDocument, source: "test", input: { name: "Demo project" } }),
    ).resolves.toMatchObject({ status: "completed" });
    await expect(
      openProject?.run({
        projectDocument,
        source: "test",
        input: { bytes: new Uint8Array([1]), fileName: "demo.fms" },
      }),
    ).resolves.toMatchObject({ status: "completed" });
    await expect(
      saveProject?.run({ projectDocument, source: "test" }),
    ).resolves.toEqual({
      message: "Project archive downloaded.",
      status: "completed",
    });
    const close = vi.fn(() => true);
    const closeDocument = {
      ...projectDocument,
      close,
      getSnapshot: () => ({ state: "ready" }),
    } as unknown as CommandContext["projectDocument"];
    expect(
      closeProject?.run({ projectDocument: closeDocument, source: "test", input: { discardChanges: true } }),
    ).toEqual({ message: "Project closed.", status: "completed" });
    expect(create).toHaveBeenCalledWith("Demo project");
    expect(open).toHaveBeenCalledWith(
      { bytes: new Uint8Array([1]), fileName: "demo.fms" },
      expect.any(Function),
      expect.objectContaining({ assertCurrent: expect.any(Function), finalize: expect.any(Function) }),
    );
    expect(save).toHaveBeenCalledOnce();
    expect(close).toHaveBeenCalledWith(true);
  });

  it("uses a deterministic browser fallback when native prompt is unavailable", async () => {
    const create = vi.fn(async () => projectResource);
    const projectDocument = {
      canSave: () => false,
      create,
    } as unknown as CommandContext["projectDocument"];
    vi.stubGlobal("window", {});
    try {
      const newProject = SHELL_COMMANDS.find(
        (candidate) => candidate.id === "workspace.new-project",
      );
      await expect(newProject?.run({ projectDocument, source: "test" })).resolves.toMatchObject({
        status: "completed",
      });
      expect(create).toHaveBeenCalledWith("Untitled project");
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("routes shared Inspector Apply and Reset commands through the pending-form registry", async () => {
    const registry = new PendingFormRegistry();
    const apply = vi.fn(async () => true);
    const reset = vi.fn(async () => undefined);
    registry.register(Symbol("inspector"), {
      apply,
      applying: false,
      dirty: true,
      mode: "staged",
      reset,
      valid: true,
    });
    const applyCommand = SHELL_COMMANDS.find(
      (candidate) => candidate.id === "workspace.apply-inspector",
    );
    const resetCommand = SHELL_COMMANDS.find(
      (candidate) => candidate.id === "workspace.reset-inspector",
    );

    expect(applyCommand?.isEnabled?.({ source: "test", pendingForms: registry })).toBe(true);
    await expect(
      applyCommand?.run({ source: "test", pendingForms: registry }),
    ).resolves.toMatchObject({ status: "completed" });
    await expect(
      resetCommand?.run({ source: "test", pendingForms: registry }),
    ).resolves.toMatchObject({ status: "completed" });
    expect(apply).toHaveBeenCalledOnce();
    expect(reset).toHaveBeenCalledOnce();
  });

  it("keeps a form-specific Apply blocker visible to the workspace command", async () => {
    const registry = new PendingFormRegistry();
    const reason = "Resolve the scene revision conflict before applying this draft.";
    const apply = vi.fn(async () => true);
    registry.register(Symbol("blocked-inspector"), {
      apply,
      applyBlockReason: reason,
      applying: false,
      dirty: true,
      mode: "staged",
      reset: vi.fn(async () => undefined),
      valid: true,
    });
    const applyCommand = SHELL_COMMANDS.find(
      (candidate) => candidate.id === "workspace.apply-inspector",
    );
    const context = { source: "test", pendingForms: registry };

    expect(applyCommand?.isEnabled?.(context)).toBe(false);
    expect(applyCommand?.disabledReason?.(context)).toBe(reason);
    await expect(applyCommand?.run(context)).resolves.toEqual({
      message: reason,
      status: "failed",
    });
    expect(apply).not.toHaveBeenCalled();
  });

  it("wires all five workspace.split-* commands to LayoutController and enforces registered partner availability", () => {
    const bus = new EventBus<KernelEventMap>();
    const layout = new LayoutController(bus);
    const singleModuleRegistry = new ModuleRegistry();
    singleModuleRegistry.register({
      id: "viewport-3d",
      title: "3D Viewport",
      version: "0.1.0",
      slots: ["viewport-main"],
      component: async () => ({ default: () => null }),
    });

    const splitBeside = SHELL_COMMANDS.find(
      (candidate) => candidate.id === "workspace.split-beside",
    );
    const splitBelow = SHELL_COMMANDS.find(
      (candidate) => candidate.id === "workspace.split-below",
    );
    const splitSwap = SHELL_COMMANDS.find(
      (candidate) => candidate.id === "workspace.split-swap",
    );
    const splitFlip = SHELL_COMMANDS.find(
      (candidate) => candidate.id === "workspace.split-flip",
    );
    const splitClose = SHELL_COMMANDS.find(
      (candidate) => candidate.id === "workspace.split-close",
    );

    expect(splitBeside).toBeDefined();
    expect(splitBelow).toBeDefined();
    expect(splitSwap).toBeDefined();
    expect(splitFlip).toBeDefined();
    expect(splitClose).toBeDefined();

    // Without a second registered center surface (or without modules), split commands fail closed.
    const singleSurfaceCtx: CommandContext = {
      layout,
      modules: singleModuleRegistry,
      source: "menu",
    };
    expect(splitBeside?.isEnabled?.({ layout, source: "menu" })).toBe(false);
    expect(splitBeside?.isEnabled?.(singleSurfaceCtx)).toBe(false);
    expect(splitBelow?.isEnabled?.(singleSurfaceCtx)).toBe(false);
    expect(splitBeside?.disabledReason?.(singleSurfaceCtx)).toBe(
      "No secondary center surface is available for split view.",
    );
    expect(splitBeside?.run(singleSurfaceCtx)).toEqual({
      message: "No secondary center surface is available for split view.",
      status: "failed",
    });
    expect(layout.get().viewportCompanion ?? null).toBeNull();

    // Register additional center surfaces in a real ModuleRegistry (typed on CommandContext).
    const modules = new ModuleRegistry();
    for (const id of ["viewport-3d", "field-map", "script-editor"]) {
      modules.register({
        id,
        title: id,
        version: "0.1.0",
        slots: ["viewport-main"],
        component: async () => ({ default: () => null }),
      });
    }
    const ctxWithModules: CommandContext = { layout, modules, source: "menu" };

    // Before opening split, swap/flip/close are disabled with explicit reasons.
    expect(splitBeside?.isEnabled?.(ctxWithModules)).toBe(true);
    expect(splitBelow?.isEnabled?.(ctxWithModules)).toBe(true);
    expect(splitSwap?.isEnabled?.(ctxWithModules)).toBe(false);
    expect(splitFlip?.isEnabled?.(ctxWithModules)).toBe(false);
    expect(splitClose?.isEnabled?.(ctxWithModules)).toBe(false);
    expect(splitSwap?.disabledReason?.(ctxWithModules)).toBe(
      "Open split view to swap panes.",
    );

    // Explicit unregistered or self-paired companion is rejected.
    expect(
      splitBeside?.run({
        ...ctxWithModules,
        input: { companionModuleId: "nonexistent-tab" },
      }),
    ).toEqual({
      message: "Requested split surface is unavailable.",
      status: "failed",
    });
    expect(
      splitBeside?.run({
        ...ctxWithModules,
        input: { companionModuleId: "viewport-3d" },
      }),
    ).toEqual({
      message: "Requested split surface is unavailable.",
      status: "failed",
    });

    // Registered viewport-main modules resolve script-editor when present.
    expect(splitBeside?.run(ctxWithModules)).toEqual({ status: "completed" });
    expect(layout.get().viewportCompanion).toEqual({
      moduleId: "script-editor",
      placement: "beside",
    });
    expect(layout.get().focusedSlot).toBe("viewport-main");
    expect(splitBeside?.isActive?.(ctxWithModules)).toBe(true);
    expect(splitBelow?.isActive?.(ctxWithModules)).toBe(false);

    // Split Down updates placement and active state.
    expect(splitBelow?.run(ctxWithModules)).toEqual({ status: "completed" });
    expect(layout.get().viewportCompanion).toEqual({
      moduleId: "script-editor",
      placement: "below",
    });
    expect(splitBelow?.isActive?.(ctxWithModules)).toBe(true);

    // Swap flips reversed without unmounting primary.
    expect(splitSwap?.isEnabled?.(ctxWithModules)).toBe(true);
    expect(splitSwap?.run(ctxWithModules)).toEqual({ status: "completed" });
    expect(layout.get().activeViewportMainModuleId).toBe("viewport-3d");
    expect(layout.get().viewportCompanion).toEqual({
      moduleId: "script-editor",
      placement: "below",
      reversed: true,
    });
    expect(splitSwap?.isActive?.(ctxWithModules)).toBe(true);

    // Flip toggles below -> beside preserving reversed.
    expect(splitFlip?.run(ctxWithModules)).toEqual({ status: "completed" });
    expect(layout.get().viewportCompanion).toEqual({
      moduleId: "script-editor",
      placement: "beside",
      reversed: true,
    });

    // Close closes the split cleanly and fails if called again when already closed.
    expect(splitClose?.run(ctxWithModules)).toEqual({ status: "completed" });
    expect(layout.get().viewportCompanion).toBeNull();
    expect(splitClose?.isEnabled?.(ctxWithModules)).toBe(false);
    expect(splitClose?.run(ctxWithModules)).toEqual({
      message: "Split view is not open.",
      status: "failed",
    });
  });

  it("promotes workspace.script-view out of disabled placeholders and activates script-editor", () => {
    const scriptView = SHELL_COMMANDS.find(
      (cmd) => cmd.id === "workspace.script-view",
    );
    expect(scriptView).toBeDefined();
    expect(scriptView?.group).not.toBe("workspace-placeholder");

    const bus = new EventBus<KernelEventMap>();
    const layout = new LayoutController(bus);
    const ctx: CommandContext = { layout, source: "menu" };

    expect(scriptView?.isActive?.(ctx)).toBe(false);
    expect(scriptView?.run(ctx)).toEqual({ status: "completed" });
    expect(layout.get().activeViewportMainModuleId).toBe("script-editor");
    expect(layout.get().focusedSlot).toBe("viewport-main");
    expect(scriptView?.isActive?.(ctx)).toBe(true);
  });

  it("preserves server session import recovery through the command registry", async () => {
    const registry = new CommandRegistry();
    registry.register(SHELL_COMMANDS.find((command) => command.id === "workspace.open-project")!);
    const projectDocument = {
      getSnapshot: () => ({ state: "empty", resource: null }),
      openFromServerPath: vi.fn().mockRejectedValue(new ControlRoomApiError(
        "Import as a session.", 422, "request-id", "session_archive_requires_import",
        { archive_kind: "session", server_path: "/scratch/session.fms", staged_import_token: "staged" },
      )),
    } as unknown as CommandContext["projectDocument"];
    const result = await registry.execute("workspace.open-project", {
      source: "test",
      input: { path: "/scratch/session.fms" },
      projectDocument,
    });
    expect(result).toMatchObject({
      status: "failed",
      message: "Import as a session.",
      sessionArchiveImport: { serverPath: "/scratch/session.fms", stagedImportToken: "staged" },
    });
  });

  it("routes workspace.open-project, workspace.save-project, and workspace.save-project-as through requestServerFileBrowser when mounted", async () => {
    const openProject = SHELL_COMMANDS.find((cmd) => cmd.id === "workspace.open-project");
    const saveProject = SHELL_COMMANDS.find((cmd) => cmd.id === "workspace.save-project");
    const saveProjectAs = SHELL_COMMANDS.find((cmd) => cmd.id === "workspace.save-project-as");
    expect(saveProjectAs?.shortcut).toBe("Ctrl+Shift+S");

    const openFromServerPath = vi.fn(async () => projectResource);
    const saveToServer = vi.fn(async (opts?: { targetPath?: string }) => ({
      durability: {
        data_file_synced: true,
        kind: "atomic_rename_fsync",
        parent_directory_synced: true,
        power_loss_qualified: true,
      },
      previous_project_id: null,
      project_id: "project-1",
      revision: 1,
      save_as: true,
      server_path: opts?.targetPath ?? "/scratch/demo.fms",
      size_bytes: 512,
      source_hash: "sha256:saved",
      workspace_item_id: "ws-1",
    }));

    const projectDocument = {
      canSave: () => true,
      getSnapshot: () => ({
        error: null,
        fileName: "demo.fms",
        hostPath: null,
        resource: projectResource,
        state: "ready",
        storageLocation: null,
      }),
      openFromServerPath,
      saveToServer,
    } as unknown as CommandContext["projectDocument"];

    const requestServerFileBrowser = vi
      .fn()
      .mockResolvedValueOnce({
        kind: "project",
        name: "remote.fms",
        path: "/scratch/remote.fms",
        workspaceItemId: null,
      })
      .mockResolvedValueOnce({
        kind: "new_file",
        name: "demo.fms",
        overwrite: false,
        path: "/scratch/demo.fms",
      })
      .mockResolvedValueOnce({
        kind: "new_file",
        name: "demo-copy.fms",
        overwrite: true,
        path: "/scratch/demo-copy.fms",
      });

    const baseCtx: CommandContext = {
      hasServerFileBrowserHost: () => true,
      projectDocument,
      requestServerFileBrowser,
      runtimeContext: {
        getSnapshot: () => ({
          capabilities: {
            multipart_upload: true,
            server_file_browser: true,
            server_project_io: true,
            session_files: true,
            streaming_download: true,
          },
          hasTauriBridge: false,
          isExplicitRemote: false,
          isLoopbackApiBase: false,
          serverMode: "remote",
        }),
      } as unknown as CommandContext["runtimeContext"],
      source: "menu",
    };

    await expect(openProject?.run(baseCtx)).resolves.toMatchObject({
      status: "completed",
    });
    expect(openFromServerPath).toHaveBeenCalledWith(
      { path: "/scratch/remote.fms", workspaceItemId: null },
      expect.any(Function),
      expect.anything(),
    );

    await expect(saveProject?.run(baseCtx)).resolves.toEqual({
      message: "Project saved to /scratch/demo.fms.",
      status: "completed",
    });
    expect(saveToServer).toHaveBeenCalledWith({
      overwrite: false,
      saveAs: true,
      targetPath: "/scratch/demo.fms",
    });

    await expect(saveProjectAs?.run(baseCtx)).resolves.toEqual({
      message: "Project saved to /scratch/demo-copy.fms.",
      status: "completed",
    });
    expect(saveToServer).toHaveBeenLastCalledWith({
      overwrite: true,
      saveAs: true,
      targetPath: "/scratch/demo-copy.fms",
    });
  });
});

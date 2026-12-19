import { canRouteStudy } from "@/kernel/runtime/computeEngineRun";
import { requestThemeToggle } from "@/design/theme/themeEvents";

import { requestComputeEngineDialogOpen } from "./compute-engine/computeEngineDialogRequest";
import { homeView } from "./homeView";
import { canPairAsViewportCompanion } from "./ViewportTabHost.model";
import {
  getWorkspaceFullscreen,
  toggleWorkspaceFullscreen,
} from "./workspaceFullscreenPreference";

import { isSessionArchiveRequiresImportError } from "../api/ControlRoomApi";
import type { CommandContext, CommandContribution } from "../commands/commandTypes";
import { SESSION_STATUS_RESOURCE_KEY } from "../resources/useSessionStatus";
import { applyAuthoringHistoryWorkspaceTransition } from "../authoring/authoringHistoryWorkspaceRestore";
import {
  pickProjectArchive,
  tauriInvoke,
} from "../persistence/ProjectDocumentController";
import {
  openAndActivateAuthoringProject,
  openAndActivateServerProject,
} from "../persistence/ScriptProjectActivation";
import { canUseLocalDesktopFs } from "../runtime/runtimeContext";

function canUseLocalDesktopFsForCommand(context: CommandContext): boolean {
  const runtimeSnapshot = context.runtimeContext?.getSnapshot();
  if (runtimeSnapshot) {
    return canUseLocalDesktopFs(runtimeSnapshot);
  }
  return Boolean(tauriInvoke());
}

function parentDirectoryOfPath(path: string | null | undefined): string | null {
  if (!path) return null;
  const trimmed = path.replace(/[\\/]+$/, "");
  const lastSlash = Math.max(trimmed.lastIndexOf("/"), trimmed.lastIndexOf("\\"));
  if (lastSlash <= 0) return null;
  return trimmed.slice(0, lastSlash);
}

interface SaveProjectAsInput {
  readonly targetPath?: string;
  readonly name?: string;
  readonly overwrite?: boolean;
  readonly forceReplaceDifferentProject?: boolean;
}

function canonicalCopyFileName(scriptPath: string): string {
  const name = scriptPath.split(/[\\/]/).pop() || "fullmag-study.py";
  return name.endsWith(".canonical.py")
    ? name
    : `${name.replace(/\.py$/, "")}.canonical.py`;
}

function exportPythonDraftBlockReason(ctx: CommandContext): string | null {
  const transition = ctx.pendingForms?.getTransitionSnapshot();
  if (!transition) return null;
  if (transition.applyingOwnerCount > 0 || transition.preparing) {
    return "Inspector changes are being applied. Save the canonical copy after they finish so the file matches the saved scene.";
  }
  if (transition.dirtyOwnerCount > 0) {
    return "Inspector has unapplied changes that would not be in the exported file. Apply or Reset them first.";
  }
  return null;
}

function currentSceneRevision(ctx: CommandContext): number | null {
  const status = ctx.resourceData?.[SESSION_STATUS_RESOURCE_KEY] as
    | { resources?: { scene_revision?: unknown } }
    | null
    | undefined;
  const revision = status?.resources?.scene_revision;
  return typeof revision === "number" && Number.isFinite(revision) ? revision : null;
}

function disabledPlaceholder(
  id: string,
  title: string,
  category: string,
  shortcut?: string,
): CommandContribution {
  return {
    id,
    title,
    category,
    group: "workspace-placeholder",
    scope: "global",
    shortcut,
    isEnabled: () => false,
    disabledReason: () => `${title} is not implemented in frontend v2 yet.`,
    run: () => ({
      message: `${title} is not implemented in frontend v2 yet.`,
      status: "failed",
    }),
  };
}

function projectDocumentUnavailableReason(
  context: Parameters<NonNullable<CommandContribution["isEnabled"]>>[0],
): string | null {
  return context.projectDocument
    ? null
    : "Project document lifecycle is unavailable in this shell.";
}

function authoringHistoryUnavailableReason(
  context: Parameters<NonNullable<CommandContribution["isEnabled"]>>[0],
): string | null {
  return context.authoringHistory
    ? null
    : "Authoring history is unavailable in this shell.";
}

function pendingFormUnavailableReason(
  context: Parameters<NonNullable<CommandContribution["isEnabled"]>>[0],
): string | null {
  return context.pendingForms
    ? null
    : "Inspector pending-form registry is unavailable in this shell.";
}

interface SplitCommandInput {
  availableModuleIds?: readonly string[];
  companionModuleId?: string;
}

function readSplitCommandInput(ctx: CommandContext): SplitCommandInput {
  const raw = ctx.input;
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) {
    return {};
  }
  const record = raw as Record<string, unknown>;
  const companionModuleId =
    typeof record.companionModuleId === "string" &&
    record.companionModuleId.trim().length > 0
      ? record.companionModuleId.trim()
      : undefined;
  const availableModuleIds = Array.isArray(record.availableModuleIds)
    ? record.availableModuleIds
        .filter((id): id is string => typeof id === "string" && id.trim().length > 0)
        .map((id) => id.trim())
    : undefined;
  return {
    ...(availableModuleIds && availableModuleIds.length > 0
      ? { availableModuleIds }
      : {}),
    ...(companionModuleId ? { companionModuleId } : {}),
  };
}

interface SplitOpenPlanReady {
  availableModuleIds: readonly string[];
  companionModuleId?: string;
  ok: true;
}

interface SplitOpenPlanUnavailable {
  ok: false;
  reason: string;
}

function resolveSplitOpenPlan(
  ctx: CommandContext,
): SplitOpenPlanReady | SplitOpenPlanUnavailable {
  if (!ctx.layout) {
    return { ok: false, reason: "Workspace layout is unavailable." };
  }
  const { availableModuleIds, companionModuleId } = readSplitCommandInput(ctx);
  const registeredModuleIds =
    availableModuleIds ??
    ctx.modules?.forSlot("viewport-main").map((manifest) => manifest.id);

  if (!registeredModuleIds || registeredModuleIds.length === 0) {
    return {
      ok: false,
      reason: "No secondary center surface is available for split view.",
    };
  }

  const active = ctx.layout.get().activeViewportMainModuleId;
  if (companionModuleId !== undefined) {
    if (
      !canPairAsViewportCompanion(active, companionModuleId) ||
      !registeredModuleIds.includes(companionModuleId)
    ) {
      return {
        ok: false,
        reason: "Requested split surface is unavailable.",
      };
    }
    return {
      availableModuleIds: registeredModuleIds,
      companionModuleId,
      ok: true,
    };
  }

  const hasDistinctPartner = registeredModuleIds.some((id) =>
    canPairAsViewportCompanion(active, id),
  );
  if (!hasDistinctPartner) {
    return {
      ok: false,
      reason: "No secondary center surface is available for split view.",
    };
  }

  return {
    availableModuleIds: registeredModuleIds,
    ok: true,
  };
}

export const SHELL_COMMANDS: CommandContribution[] = [
  {
    id: "workspace.theme-toggle",
    title: "Toggle Theme",
    group: "workspace",
    category: "Window",
    scope: "global",
    shortcut: "Ctrl+Shift+T",
    run: () => {
      requestThemeToggle();
      return { status: "completed" };
    },
  },
  {
    id: "workspace.view-3d",
    title: "3D Workspace",
    group: "workspace",
    category: "View",
    scope: "global",
    shortcut: "1",
    run: (ctx) => {
      ctx.layout?.setActiveTab("view");
      ctx.layout?.setFocusedSlot("viewport-main");
      return { status: "completed" };
    },
  },
  {
    id: "workspace.script-view",
    title: "Script View",
    group: "workspace",
    category: "View",
    scope: "global",
    isActive: (ctx) =>
      ctx.layout?.get().activeViewportMainModuleId === "script-editor",
    run: (ctx) => {
      ctx.layout?.setActiveViewportMainModule("script-editor");
      ctx.layout?.setFocusedSlot("viewport-main");
      return { status: "completed" };
    },
  },
  {
    id: "workspace.focus-selection",
    title: "Focus Selection",
    group: "workspace",
    category: "View",
    scope: "selection",
    isEnabled: (ctx) => Boolean(ctx.selection?.get().nodeId),
    disabledReason: (ctx) =>
      ctx.selection?.get().nodeId ? null : "No workspace selection is active.",
    run: (ctx) => {
      ctx.layout?.setActiveTab("view");
      ctx.layout?.setFocusedSlot("viewport-main");
      return { status: "completed" };
    },
  },
  // ── Panel visibility toggles ──────────────────────────────────────────────
  {
    id: "panels:explorer:toggle",
    title: "Toggle Explorer",
    group: "layout",
    category: "View",
    scope: "global",
    isActive: (ctx) => ctx.layout?.get().panelVisible.left ?? true,
    run: (ctx) => {
      ctx.layout?.togglePanel("left");
      return { status: "completed" };
    },
  },
  {
    id: "panels:inspector:toggle",
    title: "Toggle Inspector",
    group: "layout",
    category: "View",
    scope: "global",
    isActive: (ctx) => ctx.layout?.get().panelVisible.right ?? true,
    run: (ctx) => {
      ctx.layout?.togglePanel("right");
      return { status: "completed" };
    },
  },
  {
    id: "panels:footer:toggle",
    title: "Toggle Footer",
    group: "layout",
    category: "View",
    scope: "global",
    isActive: (ctx) => ctx.layout?.get().panelVisible.bottom ?? true,
    run: (ctx) => {
      ctx.layout?.togglePanel("bottom");
      return { status: "completed" };
    },
  },
  {
    id: "workspace.fullscreen-toggle",
    title: "Full Screen Workspace",
    group: "layout",
    category: "View",
    scope: "global",
    shortcut: "Alt+Shift+F",
    isActive: () => getWorkspaceFullscreen(),
    run: () => {
      toggleWorkspaceFullscreen();
      return { status: "completed" };
    },
  },
  // ── Center split-screen commands (ADR 0091) ───────────────────────────────
  {
    id: "workspace.split-beside",
    title: "Split Right",
    group: "layout",
    category: "View",
    scope: "global",
    isEnabled: (ctx) => resolveSplitOpenPlan(ctx).ok,
    disabledReason: (ctx) => {
      const plan = resolveSplitOpenPlan(ctx);
      return plan.ok ? null : plan.reason;
    },
    isActive: (ctx) =>
      ctx.layout?.get().viewportCompanion?.placement === "beside",
    run: (ctx) => {
      const plan = resolveSplitOpenPlan(ctx);
      if (!plan.ok || !ctx.layout) {
        return {
          message: plan.ok ? "Workspace layout is unavailable." : plan.reason,
          status: "failed",
        };
      }
      ctx.layout.openCenterSplit(
        "beside",
        plan.companionModuleId,
        plan.availableModuleIds,
      );
      if (!ctx.layout.get().viewportCompanion) {
        return {
          message: "No secondary center surface is available for split view.",
          status: "failed",
        };
      }
      ctx.layout.setFocusedSlot("viewport-main");
      return { status: "completed" };
    },
  },
  {
    id: "workspace.split-below",
    title: "Split Down",
    group: "layout",
    category: "View",
    scope: "global",
    isEnabled: (ctx) => resolveSplitOpenPlan(ctx).ok,
    disabledReason: (ctx) => {
      const plan = resolveSplitOpenPlan(ctx);
      return plan.ok ? null : plan.reason;
    },
    isActive: (ctx) =>
      ctx.layout?.get().viewportCompanion?.placement === "below",
    run: (ctx) => {
      const plan = resolveSplitOpenPlan(ctx);
      if (!plan.ok || !ctx.layout) {
        return {
          message: plan.ok ? "Workspace layout is unavailable." : plan.reason,
          status: "failed",
        };
      }
      ctx.layout.openCenterSplit(
        "below",
        plan.companionModuleId,
        plan.availableModuleIds,
      );
      if (!ctx.layout.get().viewportCompanion) {
        return {
          message: "No secondary center surface is available for split view.",
          status: "failed",
        };
      }
      ctx.layout.setFocusedSlot("viewport-main");
      return { status: "completed" };
    },
  },
  {
    id: "workspace.split-swap",
    title: "Swap Split Panes",
    group: "layout",
    category: "View",
    scope: "global",
    isEnabled: (ctx) => Boolean(ctx.layout?.get().viewportCompanion),
    disabledReason: (ctx) => {
      if (!ctx.layout) return "Workspace layout is unavailable.";
      return ctx.layout.get().viewportCompanion
        ? null
        : "Open split view to swap panes.";
    },
    isActive: (ctx) => Boolean(ctx.layout?.get().viewportCompanion?.reversed),
    run: (ctx) => {
      if (!ctx.layout) {
        return {
          message: "Workspace layout is unavailable.",
          status: "failed",
        };
      }
      if (!ctx.layout.get().viewportCompanion) {
        return {
          message: "Open split view to swap panes.",
          status: "failed",
        };
      }
      ctx.layout.swapViewportSplit();
      ctx.layout.setFocusedSlot("viewport-main");
      return { status: "completed" };
    },
  },
  {
    id: "workspace.split-flip",
    title: "Flip Split Orientation",
    group: "layout",
    category: "View",
    scope: "global",
    isEnabled: (ctx) => Boolean(ctx.layout?.get().viewportCompanion),
    disabledReason: (ctx) => {
      if (!ctx.layout) return "Workspace layout is unavailable.";
      return ctx.layout.get().viewportCompanion
        ? null
        : "Open split view to flip orientation.";
    },
    run: (ctx) => {
      if (!ctx.layout) {
        return {
          message: "Workspace layout is unavailable.",
          status: "failed",
        };
      }
      if (!ctx.layout.get().viewportCompanion) {
        return {
          message: "Open split view to flip orientation.",
          status: "failed",
        };
      }
      ctx.layout.toggleViewportSplitPlacement();
      ctx.layout.setFocusedSlot("viewport-main");
      return { status: "completed" };
    },
  },
  {
    id: "workspace.split-close",
    title: "Close Split View",
    group: "layout",
    category: "View",
    scope: "global",
    isEnabled: (ctx) => Boolean(ctx.layout?.get().viewportCompanion),
    disabledReason: (ctx) => {
      if (!ctx.layout) return "Workspace layout is unavailable.";
      return ctx.layout.get().viewportCompanion
        ? null
        : "Split view is not open.";
    },
    run: (ctx) => {
      if (!ctx.layout) {
        return {
          message: "Workspace layout is unavailable.",
          status: "failed",
        };
      }
      if (!ctx.layout.get().viewportCompanion) {
        return {
          message: "Split view is not open.",
          status: "failed",
        };
      }
      ctx.layout.setViewportCompanion(null);
      ctx.layout.setFocusedSlot("viewport-main");
      return { status: "completed" };
    },
  },
  disabledPlaceholder("workspace.preferences", "Preferences", "Application"),
  disabledPlaceholder("workspace.docs", "Physics Documentation", "Application"),
  disabledPlaceholder("workspace.about", "About Fullmag", "Application"),
  {
    id: "workspace.home",
    title: "Start screen",
    group: "workspace",
    category: "View",
    scope: "global",
    run: () => {
      homeView.open();
      return { status: "completed" };
    },
  },
  {
    id: "workspace.return-to-workspace",
    title: "Return to workspace",
    group: "workspace",
    category: "View",
    scope: "global",
    isEnabled: () => homeView.isOpen(),
    disabledReason: () => homeView.isOpen() ? null : "The start screen is not open.",
    run: () => {
      homeView.close();
      return { status: "completed" };
    },
  },
  {
    id: "workspace.new-problem",
    title: "New Problem",
    group: "workspace",
    category: "File",
    scope: "global",
    shortcut: "Ctrl+N",
    run: (ctx) => {
      const requested = (ctx.input as { solver?: unknown } | null | undefined)?.solver;
      ctx.bus?.emit("workspace:new-problem-requested", {
        source:
          ctx.source === "shortcut"
            ? "shortcut"
            : ctx.source === "menu"
              ? "menu"
              : "workspace",
        ...(requested === "FDM" || requested === "FEM" ? { solver: requested } : {}),
      });
      return { status: "completed" };
    },
  },
  {
    id: "workspace.new-project",
    title: "New Project",
    group: "workspace-document",
    category: "File",
    scope: "global",
    shortcut: "Ctrl+Shift+N",
    isEnabled: (context) => projectDocumentUnavailableReason(context) === null,
    disabledReason: projectDocumentUnavailableReason,
    run: async (context) => {
      if (!context.projectDocument) {
        return {
          message: projectDocumentUnavailableReason(context) ?? "Project document lifecycle is unavailable.",
          status: "failed",
        };
      }
      const input = context.input as { name?: string } | null | undefined;
      const promptedName =
        input?.name ??
        (typeof window === "undefined" || typeof window.prompt !== "function"
          ? "Untitled project"
          : window.prompt("Project name", "Untitled project"));
      if (promptedName === null) {
        return { message: "Project creation cancelled.", status: "cancelled" };
      }
      const resource = await context.projectDocument.create(promptedName);
      context.authoringHistory?.clear();
      return {
        message: `Created project ${resource.name}.`,
        status: "completed",
      };
    },
  },
  {
    id: "workspace.open-project",
    title: "Open Project",
    group: "workspace-document",
    category: "File",
    scope: "global",
    shortcut: "Ctrl+O",
    isEnabled: (context) => projectDocumentUnavailableReason(context) === null,
    disabledReason: projectDocumentUnavailableReason,
    run: async (context) => {
      if (!context.projectDocument) {
        return {
          message: projectDocumentUnavailableReason(context) ?? "Project document lifecycle is unavailable.",
          status: "failed",
        };
      }
      const input = context.input as
        | { bytes: Uint8Array; fileName: string; hostPath?: string }
        | { path?: string; workspaceItemId?: string; includeArchiveBase64?: boolean }
        | null
        | undefined;
      if (input && "bytes" in input && input.bytes instanceof Uint8Array) {
        const resource = await openAndActivateAuthoringProject(context, input);
        return {
          message: `Opened project ${resource.name}.`,
          status: "completed",
        };
      }
      if (input && ("path" in input || "workspaceItemId" in input)) {
        try {
          const resource = await openAndActivateServerProject(context, input);
          return {
            message: `Opened project ${resource.name}.`,
            status: "completed",
          };
        } catch (error) {
          if (!isSessionArchiveRequiresImportError(error)) throw error;
          return {
            status: "failed",
            message: error.message,
            sessionArchiveImport: {
              serverPath: error.details.server_path ?? input.path ?? null,
              stagedImportToken: error.details.staged_import_token ?? null,
            },
          };
        }
      }
      const canUseDesktopFs = canUseLocalDesktopFsForCommand(context);
      const serverBrowserAvailable =
        Boolean(context.hasServerFileBrowserHost?.()) &&
        typeof context.requestServerFileBrowser === "function";
      const runtimeSnapshot = context.runtimeContext?.getSnapshot();
      const preferServerBrowser =
        serverBrowserAvailable &&
        (!canUseDesktopFs || Boolean(runtimeSnapshot?.capabilities.server_file_browser));
      if (preferServerBrowser && context.requestServerFileBrowser) {
        const selection = await context.requestServerFileBrowser({
          allowCreateFolder: false,
          allowUpload: true,
          confirmLabel: "Open",
          extensions: [".fms"],
          mode: "open-file",
          title: "Open Project",
        });
        if (!selection) {
          return { message: "No project file selected.", status: "cancelled" };
        }
        const resource = await openAndActivateServerProject(context, {
          path: selection.path,
          workspaceItemId: selection.workspaceItemId,
        });
        return {
          message: `Opened project ${resource.name}.`,
          status: "completed",
        };
      }
      const source = await pickProjectArchive({
        canUseLocalDesktopFs: canUseDesktopFs,
      });
      if (!source) {
        return { message: "No project file selected.", status: "cancelled" };
      }
      const resource = await openAndActivateAuthoringProject(context, source);
      return {
        message: `Opened project ${resource.name}.`,
        status: "completed",
      };
    },
  },
  {
    id: "workspace.save-project",
    title: "Save Project",
    group: "workspace-document",
    category: "File",
    scope: "global",
    shortcut: "Ctrl+S",
    isEnabled: (context) => Boolean(context.projectDocument?.canSave()),
    disabledReason: (context) => {
      if (!context.projectDocument) return projectDocumentUnavailableReason(context);
      if (context.projectDocument.canSave()) return null;
      return "Open a writable project before saving.";
    },
    run: async (context) => {
      if (!context.projectDocument) {
        return {
          message: projectDocumentUnavailableReason(context) ?? "Project document lifecycle is unavailable.",
          status: "failed",
        };
      }
      const snapshot = context.projectDocument.getSnapshot?.();
      if (snapshot?.storageLocation?.kind === "server") {
        const saved = await context.projectDocument.saveToServer();
        return {
          message: `Project saved to ${saved.server_path}.`,
          status: "completed",
        };
      }
      const canUseDesktopFs = canUseLocalDesktopFsForCommand(context);
      const serverBrowserAvailable =
        Boolean(context.hasServerFileBrowserHost?.()) &&
        typeof context.requestServerFileBrowser === "function";
      const runtimeSnapshot = context.runtimeContext?.getSnapshot();
      const shouldPromptServerSaveAs =
        snapshot?.storageLocation == null &&
        serverBrowserAvailable &&
        (!canUseDesktopFs || Boolean(runtimeSnapshot?.capabilities.server_project_io));
      if (shouldPromptServerSaveAs && context.requestServerFileBrowser) {
        const selection = await context.requestServerFileBrowser({
          allowCreateFolder: true,
          allowUpload: false,
          confirmLabel: "Save",
          defaultExtension: ".fms",
          extensions: [".fms"],
          initialFileName: snapshot?.fileName ?? "fullmag-project.fms",
          mode: "save-file",
          title: "Save Project",
        });
        if (!selection) {
          return { message: "Project save cancelled.", status: "cancelled" };
        }
        const saved = await context.projectDocument.saveToServer({
          overwrite: selection.overwrite,
          saveAs: true,
          targetPath: selection.path,
        });
        return {
          message: `Project saved to ${saved.server_path}.`,
          status: "completed",
        };
      }
      await context.projectDocument.save();
      const postSnapshot = context.projectDocument.getSnapshot?.();
      if (postSnapshot?.storageLocation?.kind === "server") {
        return {
          message: `Project saved to ${postSnapshot.storageLocation.path}.`,
          status: "completed",
        };
      }
      return {
        message:
          canUseDesktopFs && Boolean(tauriInvoke())
            ? "Project saved to the host filesystem."
            : "Project archive downloaded.",
        status: "completed",
      };
    },
  },
  {
    id: "workspace.save-project-as",
    title: "Save Project As…",
    group: "workspace-document",
    category: "File",
    scope: "global",
    shortcut: "Ctrl+Shift+S",
    isEnabled: (context) => Boolean(context.projectDocument?.canSave()),
    disabledReason: (context) => {
      if (!context.projectDocument) return projectDocumentUnavailableReason(context);
      if (context.projectDocument.canSave()) return null;
      return "Open a writable project before saving.";
    },
    run: async (context) => {
      if (!context.projectDocument) {
        return {
          message: projectDocumentUnavailableReason(context) ?? "Project document lifecycle is unavailable.",
          status: "failed",
        };
      }
      const input = context.input as SaveProjectAsInput | null | undefined;
      if (input?.targetPath) {
        const saved = await context.projectDocument.saveToServer({
          forceReplaceDifferentProject: input.forceReplaceDifferentProject,
          name: input.name,
          overwrite: input.overwrite,
          saveAs: true,
          targetPath: input.targetPath,
        });
        return {
          message: `Project saved to ${saved.server_path}.`,
          status: "completed",
        };
      }
      const snapshot = context.projectDocument.getSnapshot?.();
      const serverBrowserAvailable =
        Boolean(context.hasServerFileBrowserHost?.()) &&
        typeof context.requestServerFileBrowser === "function";
      if (serverBrowserAvailable && context.requestServerFileBrowser) {
        const initialPath =
          snapshot?.storageLocation?.kind === "server"
            ? parentDirectoryOfPath(snapshot.storageLocation.path)
            : null;
        const selection = await context.requestServerFileBrowser({
          allowCreateFolder: true,
          allowUpload: false,
          confirmLabel: "Save As",
          defaultExtension: ".fms",
          extensions: [".fms"],
          initialFileName: snapshot?.fileName ?? "fullmag-project.fms",
          initialPath,
          mode: "save-file",
          title: "Save Project As",
        });
        if (!selection) {
          return { message: "Save Project As cancelled.", status: "cancelled" };
        }
        const saved = await context.projectDocument.saveToServer({
          overwrite: selection.overwrite,
          saveAs: true,
          targetPath: selection.path,
        });
        return {
          message: `Project saved to ${saved.server_path}.`,
          status: "completed",
        };
      }
      await context.projectDocument.save();
      return {
        message:
          canUseLocalDesktopFsForCommand(context) && Boolean(tauriInvoke())
            ? "Project saved to the host filesystem."
            : "Project archive downloaded.",
        status: "completed",
      };
    },
  },
  {
    id: "workspace.close-project",
    title: "Close Project",
    group: "workspace-document",
    category: "File",
    scope: "global",
    shortcut: "Ctrl+W",
    isEnabled: (context) => {
      const state = context.projectDocument?.getSnapshot().state;
      return state === "ready" || state === "error";
    },
    disabledReason: (context) =>
      context.projectDocument?.getSnapshot().state === "ready" ||
      context.projectDocument?.getSnapshot().state === "error"
        ? null
        : "No project document is open.",
    run: (context) => {
      if (!context.projectDocument) {
        return {
          message: projectDocumentUnavailableReason(context) ?? "Project document lifecycle is unavailable.",
          status: "failed",
        };
      }
      const input = context.input as { discardChanges?: boolean } | null | undefined;
      const closed = context.projectDocument.close(input?.discardChanges ?? false);
      if (closed) context.authoringHistory?.clear();
      return closed
        ? { message: "Project closed.", status: "completed" }
        : { message: "Project close cancelled.", status: "cancelled" };
    },
  },
  {
    id: "workspace.export-python",
    title: "Save canonical copy as…",
    group: "workspace",
    category: "File",
    scope: "workspace",
    isEnabled: (ctx) => Boolean(ctx.api) && exportPythonDraftBlockReason(ctx) === null,
    disabledReason: (ctx) =>
      ctx.api
        ? exportPythonDraftBlockReason(ctx)
        : "Save canonical copy requires an active workspace API.",
    run: async (ctx) => {
      if (!ctx.api) {
        return {
          message: "Save canonical copy requires an active workspace API.",
          status: "failed",
        };
      }
      // Drafts are never applied implicitly: the file must match the saved
      // scene, so dirty or applying Inspector forms block the export.
      const draftBlock = exportPythonDraftBlockReason(ctx);
      if (draftBlock) {
        return { message: draftBlock, status: "failed" };
      }
      const requestOptions = ctx.sessionScopeKey
        ? { sessionScopeKey: ctx.sessionScopeKey }
        : undefined;
      const expectedSceneRevision = currentSceneRevision(ctx);
      // The API writes the canonical script to a managed copy when the session
      // script is a user file; the user's own source is never overwritten.
      // The sync response carries the source rendered from one scene
      // revision, so no second GET can mix revisions.
      const sync = await ctx.api.model.syncAuthoringScript(
        expectedSceneRevision === null
          ? {}
          : { expected_scene_revision: expectedSceneRevision },
        requestOptions,
      );
      if (typeof sync.source !== "string") {
        return {
          message:
            "Canonical copy was not saved: the API did not return the rendered source for this scene revision.",
          status: "failed",
        };
      }
      const exportInput =
        ctx.input && typeof ctx.input === "object"
          ? (ctx.input as {
              saveToServer?: boolean;
              targetPath?: string;
              overwrite?: boolean;
            })
          : null;
      let serverTargetPath =
        typeof exportInput?.targetPath === "string" && exportInput.targetPath.trim().length > 0
          ? exportInput.targetPath.trim()
          : null;
      let serverOverwrite = exportInput?.overwrite === true;
      if (
        !serverTargetPath &&
        exportInput?.saveToServer === true &&
        ctx.hasServerFileBrowserHost?.() &&
        ctx.requestServerFileBrowser
      ) {
        const picked = await ctx.requestServerFileBrowser({
          mode: "save-file",
          title: "Save canonical Python copy to server",
          confirmLabel: "Save to Server",
          initialFileName: canonicalCopyFileName(sync.script_path),
          defaultExtension: ".py",
          extensions: [".py"],
          allowCreateFolder: true,
        });
        if (!picked?.path) {
          return { message: "Canonical copy export cancelled.", status: "cancelled" };
        }
        serverTargetPath = picked.path;
        serverOverwrite = picked.overwrite === true;
      }
      if (serverTargetPath && typeof ctx.api.model.saveScriptAs === "function") {
        const saved = await ctx.api.model.saveScriptAs(
          {
            target_path: serverTargetPath,
            source: sync.source,
            overwrite: serverOverwrite,
            bind_session: false,
          },
          requestOptions,
        );
        const revisionNote =
          typeof sync.scene_revision === "number"
            ? ` Scene revision ${sync.scene_revision}.`
            : "";
        const fidelityNote = ` Round-trip fidelity: ${!sync.fidelity || sync.fidelity === "not_checked" ? "not checked" : sync.fidelity}.`;
        return {
          message: `Canonical Python saved on server to ${saved.saved_path}.${revisionNote}${fidelityNote}`,
          status: "completed",
        };
      }
      if (typeof document !== "undefined") {
        const blob = new Blob([sync.source], { type: "text/x-python;charset=utf-8" });
        const href = URL.createObjectURL(blob);
        const anchor = document.createElement("a");
        anchor.download = canonicalCopyFileName(sync.script_path);
        anchor.href = href;
        anchor.click();
        URL.revokeObjectURL(href);
      }
      const revisionNote =
        typeof sync.scene_revision === "number"
          ? ` Scene revision ${sync.scene_revision}.`
          : "";
      const fidelityNote = ` Round-trip fidelity: ${!sync.fidelity || sync.fidelity === "not_checked" ? "not checked" : sync.fidelity}.`;
      return {
        message: (sync.source_script_modified
          ? `Canonical Python saved from ${sync.script_path}.`
          : `Canonical copy saved; your script was not modified (managed copy: ${sync.script_path}).`) +
          revisionNote + fidelityNote,
        status: "completed",
      };
    },
  },
  {
    id: "workspace.apply-inspector",
    title: "Apply Inspector Changes",
    group: "workspace-authoring",
    category: "Edit",
    scope: "selection",
    shortcut: "Ctrl+Shift+Enter",
    isEnabled: (context) => context.pendingForms?.canApply() ?? false,
    disabledReason: (context) => {
      const unavailable = pendingFormUnavailableReason(context);
      if (unavailable) return unavailable;
      const snapshot = context.pendingForms?.getSnapshot();
      if (!snapshot?.active) return "No Inspector form is active.";
      if (snapshot.lockReason) return snapshot.lockReason;
      if (snapshot.applyBlockReason) return snapshot.applyBlockReason;
      if (snapshot.applying) return "Inspector changes are already being applied.";
      if (!snapshot.dirty) return "There are no unapplied Inspector changes.";
      if (!snapshot.valid) return "Resolve Inspector validation errors before applying.";
      return null;
    },
    run: async (context) => {
      if (!context.pendingForms) {
        return {
          message: pendingFormUnavailableReason(context) ?? "Inspector pending-form registry is unavailable.",
          status: "failed",
        };
      }
      return context.pendingForms.apply();
    },
  },
  {
    id: "workspace.reset-inspector",
    title: "Reset Inspector Changes",
    group: "workspace-authoring",
    category: "Edit",
    scope: "selection",
    isEnabled: (context) => context.pendingForms?.canReset() ?? false,
    disabledReason: (context) => {
      const unavailable = pendingFormUnavailableReason(context);
      if (unavailable) return unavailable;
      const snapshot = context.pendingForms?.getSnapshot();
      if (!snapshot?.active) return "No Inspector form is active.";
      if (snapshot.applying) return "Inspector changes are already being applied.";
      return snapshot.canReset ? null : "There are no unapplied Inspector changes.";
    },
    run: async (context) => {
      if (!context.pendingForms) {
        return {
          message: pendingFormUnavailableReason(context) ?? "Inspector pending-form registry is unavailable.",
          status: "failed",
        };
      }
      return context.pendingForms.reset();
    },
  },
  {
    id: "workspace.undo",
    title: "Undo",
    group: "workspace-authoring",
    category: "Edit",
    scope: "global",
    shortcut: "Ctrl+Z",
    isEnabled: (context) =>
      context.authoringHistory?.canUndo() ?? false,
    disabledReason: (context) => {
      const unavailable = authoringHistoryUnavailableReason(context);
      if (unavailable) return unavailable;
      return context.authoringHistory?.canUndo()
        ? null
        : "There is no committed authoring change to undo.";
    },
    run: async (context) => {
      if (!context.authoringHistory) {
        return {
          message: authoringHistoryUnavailableReason(context) ?? "Authoring history is unavailable.",
          status: "failed",
        };
      }
      return context.authoringHistory.undo(context.sessionScopeKey, (transition) => {
        if (context.isCurrentSessionScope?.() === false) return;
        applyAuthoringHistoryWorkspaceTransition(context, transition);
      });
    },
  },
  {
    id: "workspace.redo",
    title: "Redo",
    group: "workspace-authoring",
    category: "Edit",
    scope: "global",
    shortcut: "Ctrl+Y",
    isEnabled: (context) =>
      context.authoringHistory?.canRedo() ?? false,
    disabledReason: (context) => {
      const unavailable = authoringHistoryUnavailableReason(context);
      if (unavailable) return unavailable;
      return context.authoringHistory?.canRedo()
        ? null
        : "There is no undone authoring change to redo.";
    },
    run: async (context) => {
      if (!context.authoringHistory) {
        return {
          message: authoringHistoryUnavailableReason(context) ?? "Authoring history is unavailable.",
          status: "failed",
        };
      }
      return context.authoringHistory.redo(context.sessionScopeKey, (transition) => {
        if (context.isCurrentSessionScope?.() === false) return;
        applyAuthoringHistoryWorkspaceTransition(context, transition);
      });
    },
  },
  {
    id: "simulation.compute-engine",
    title: "Compute Engine…",
    group: "workspace-simulation",
    category: "Simulation",
    scope: "global",
    shortcut: "Ctrl+Shift+E",
    isEnabled: canRouteStudy,
    run: async (context) => {
      if (!canRouteStudy(context)) return { status: "cancelled" };
      requestComputeEngineDialogOpen();
      return {
        message: "Opened Compute Engine configuration.",
        status: "completed",
      };
    },
  },
  disabledPlaceholder("workspace.view-2d", "2D Slice Workspace", "View", "2"),
  disabledPlaceholder("execution.fdm-cpu", "FDM CPU", "Simulation"),
  disabledPlaceholder("execution.fdm-gpu", "FDM GPU", "Simulation"),
  disabledPlaceholder("execution.fem-cpu", "FEM CPU", "Simulation"),
  disabledPlaceholder("workspace.diagnostics", "Diagnostics", "Tools"),
  disabledPlaceholder("workspace.api-console", "API Console", "Tools"),
];

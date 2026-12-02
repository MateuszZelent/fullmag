import type { CommandContext } from "@/kernel/commands/commandTypes";
import type { LayoutController } from "@/kernel/layout/LayoutController";
import type { ModuleManifest } from "@/kernel/types";

import {
  invokeScriptApplyToScene,
  invokeScriptSaveToDisk,
} from "./scriptEditorHostActions";
import { scriptEditorStore } from "./scriptEditorStore";

type ScriptLayoutFocusTarget = Pick<
  LayoutController,
  "get" | "setActiveViewportMainModule" | "setFocusedCenterPane" | "setFocusedSlot"
>;

/**
 * Focuses `script-editor` without collapsing an active Split-Screen layout
 * (e.g. `3D | Script`). When `script-editor` is already visible in the
 * companion pane, focuses that companion pane so the primary 3D WebGL viewport
 * stays mounted and visible.
 */
export function focusOrOpenScriptEditor(
  layout: Partial<ScriptLayoutFocusTarget> | null | undefined,
): void {
  if (!layout) return;
  const state = layout.get?.();
  if (state?.viewportCompanion?.moduleId === "script-editor") {
    layout.setFocusedCenterPane?.("companion");
    layout.setFocusedSlot?.("viewport-main");
    return;
  }
  if (state?.activeViewportMainModuleId === "script-editor") {
    layout.setFocusedCenterPane?.("primary");
    layout.setFocusedSlot?.("viewport-main");
    return;
  }
  layout.setActiveViewportMainModule?.("script-editor");
  layout.setFocusedSlot?.("viewport-main");
}

function openScriptEditor(context: CommandContext) {
  focusOrOpenScriptEditor(context.layout);
  return { status: "completed" as const };
}

export const scriptEditorManifest: ModuleManifest = {
  id: "script-editor",
  title: "Script",
  version: "1.0.0",
  slots: ["viewport-main"],
  component: () => import("./ScriptEditorModule"),
  contributes: {
    commands: [
      {
        id: "script-editor.open",
        title: "Open Script Editor",
        group: "script-editor",
        category: "Viewport",
        scope: "viewport",
        isActive: (context) => {
          const layoutState = context.layout?.get();
          return (
            layoutState?.activeViewportMainModuleId === "script-editor" ||
            layoutState?.viewportCompanion?.moduleId === "script-editor"
          );
        },
        run: openScriptEditor,
      },
      {
        id: "script-editor.toggle-wrap",
        title: "Toggle Script Word Wrap",
        group: "script-editor",
        category: "View",
        scope: "viewport",
        shortcut: "Alt+Z",
        isActive: () => scriptEditorStore.getSnapshot().lineWrap,
        run: () => {
          const wrapped = scriptEditorStore.toggleLineWrap();
          return {
            status: "completed" as const,
            message: wrapped ? "Script word wrap enabled." : "Script word wrap disabled.",
          };
        },
      },
      {
        id: "script-editor.toggle-diff",
        title: "Review Script Diff",
        group: "script-editor",
        category: "View",
        scope: "viewport",
        isActive: () => scriptEditorStore.getSnapshot().diffMode !== "off",
        run: (context) => {
          const snapshot = scriptEditorStore.getSnapshot();
          const nextMode =
            snapshot.diffMode !== "off"
              ? "off"
              : snapshot.diskConflict && snapshot.diskSource !== null
                ? "disk"
                : "applied";
          scriptEditorStore.setDiffMode(nextMode);
          focusOrOpenScriptEditor(context.layout);
          return {
            status: "completed" as const,
            message:
              nextMode === "off"
                ? "Inline script diff hidden."
                : `Showing inline script diff (${nextMode}).`,
          };
        },
      },
      {
        id: "script-editor.apply",
        title: "Apply Script to Scene",
        group: "script-editor",
        category: "Edit",
        scope: "workspace",
        shortcut: "Ctrl+Enter",
        isEnabled: () => !scriptEditorStore.getSnapshot().runLocked,
        disabledReason: () => {
          const snapshot = scriptEditorStore.getSnapshot();
          return snapshot.runLocked
            ? (snapshot.runLockedReason ??
              "Cannot apply script changes while a simulation run is active.")
            : null;
        },
        run: async () => invokeScriptApplyToScene(),
      },
      {
        id: "script-editor.save",
        title: "Save Script",
        group: "script-editor",
        category: "File",
        scope: "workspace",
        isEnabled: () => {
          const snapshot = scriptEditorStore.getSnapshot();
          return snapshot.diskWritePolicy !== "export_copy_only";
        },
        disabledReason: () => {
          const snapshot = scriptEditorStore.getSnapshot();
          if (snapshot.diskWritePolicy === "export_copy_only") {
            return "This session script is read-only; export a canonical copy instead.";
          }
          return null;
        },
        run: async () => invokeScriptSaveToDisk("session_script"),
      },
    ],
  },
};

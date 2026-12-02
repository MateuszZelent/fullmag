import type { CommandContext } from "@/kernel/commands/commandTypes";
import type { ModuleManifest } from "@/kernel/types";

import {
  invokeScriptApplyToScene,
  invokeScriptSaveToDisk,
} from "./scriptEditorHostActions";
import { scriptEditorStore } from "./scriptEditorStore";

function openScriptEditor(context: CommandContext) {
  context.layout?.setActiveViewportMainModule("script-editor");
  context.layout?.setFocusedSlot("viewport-main");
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
        isActive: (context) =>
          context.layout?.get().activeViewportMainModuleId === "script-editor",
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
          context.layout?.setActiveViewportMainModule("script-editor");
          context.layout?.setFocusedSlot("viewport-main");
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

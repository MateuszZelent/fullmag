"use client";

import type { SessionFileEntryResource } from "@/kernel/api/apiTypes";
import { scriptEditorStore } from "./scriptEditorStore";

export interface ScriptEditorActionResult {
  readonly status: "completed" | "cancelled" | "failed";
  readonly message?: string;
}

export interface ScriptApplyActionInput {
  readonly source: string;
  readonly bufferRevision: number;
  readonly cursorByteOffset: number;
}

export interface ScriptSaveActionInput {
  readonly source: string;
  readonly bufferRevision: number;
  readonly target: "session_script" | "managed_copy";
  readonly forceOverwrite?: boolean;
}

export interface ScriptAnalyzeActionInput {
  readonly source: string;
  readonly bufferRevision: number;
  readonly cursorByteOffset: number;
}

export interface ScriptEditorHostActions {
  readonly bindSessionScript?: (
    entry: Pick<SessionFileEntryResource, "absolute_path" | "relative_path">,
    sessionId: string,
    sessionScopeKey: string,
  ) => Promise<ScriptEditorActionResult>;
  readonly applyToScene?: (
    input: ScriptApplyActionInput,
  ) => Promise<ScriptEditorActionResult> | ScriptEditorActionResult;
  readonly saveToDisk?: (
    input: ScriptSaveActionInput,
  ) => Promise<ScriptEditorActionResult> | ScriptEditorActionResult;
  readonly requestAnalyze?: (
    input: ScriptAnalyzeActionInput,
  ) => Promise<void> | void;
  readonly reloadFromDisk?: () =>
    | Promise<ScriptEditorActionResult>
    | ScriptEditorActionResult;
  readonly keepBuffer?: () =>
    | Promise<ScriptEditorActionResult>
    | ScriptEditorActionResult;
  readonly syncUnpatchedScript?: () =>
    | Promise<ScriptEditorActionResult>
    | ScriptEditorActionResult;
  readonly reviewUnpatchedInScript?: () => void;
}

let registeredHostActions: ScriptEditorHostActions = {};

/**
 * Registers the active workspace's API-backed script actions (`apply`, `save`,
 * `analyze`, conflict resolution). Returns a cleanup callback that unregisters
 * only if this handler object is still active.
 */
export function registerScriptEditorHostActions(
  actions: ScriptEditorHostActions,
): () => void {
  registeredHostActions = actions;
  return () => {
    if (registeredHostActions === actions) {
      registeredHostActions = {};
    }
  };
}

export function getScriptEditorHostActions(): ScriptEditorHostActions {
  return registeredHostActions;
}

export async function invokeScriptApplyToScene(
  override?: ScriptEditorHostActions["applyToScene"],
): Promise<ScriptEditorActionResult> {
  const state = scriptEditorStore.getSnapshot();
  if (state.runLocked) {
    return {
      status: "failed",
      message:
        state.runLockedReason ??
        "Cannot apply script changes while a simulation run is active.",
    };
  }
  const handler = override ?? registeredHostActions.applyToScene;
  if (!handler) {
    return {
      status: "failed",
      message: "Script authoring API bridge is not connected.",
    };
  }
  return handler({
    source: state.bufferSource,
    bufferRevision: state.bufferRevision,
    cursorByteOffset: state.cursorByteOffset,
  });
}

export async function invokeScriptSaveToDisk(
  target: "session_script" | "managed_copy" = "session_script",
  override?: ScriptEditorHostActions["saveToDisk"],
  options?: { readonly forceOverwrite?: boolean },
): Promise<ScriptEditorActionResult> {
  const state = scriptEditorStore.getSnapshot();
  if (target === "session_script" && state.diskWritePolicy === "export_copy_only") {
    return {
      status: "failed",
      message:
        "This session script is read-only; export a canonical copy instead.",
    };
  }
  const handler = override ?? registeredHostActions.saveToDisk;
  if (!handler) {
    return {
      status: "failed",
      message: "Script save bridge is not connected.",
    };
  }
  return handler({
    source: state.bufferSource,
    bufferRevision: state.bufferRevision,
    target,
    forceOverwrite: options?.forceOverwrite,
  });
}

export async function invokeScriptReloadFromDisk(
  override?: ScriptEditorHostActions["reloadFromDisk"],
): Promise<ScriptEditorActionResult> {
  const handler = override ?? registeredHostActions.reloadFromDisk;
  if (!handler) {
    return {
      status: "failed",
      message: "Script reload bridge is not connected.",
    };
  }
  return handler();
}

export async function invokeScriptKeepBuffer(
  override?: ScriptEditorHostActions["keepBuffer"],
): Promise<ScriptEditorActionResult> {
  const handler = override ?? registeredHostActions.keepBuffer;
  if (!handler) {
    scriptEditorStore.resolveDiskConflict({ action: "keep_buffer" });
    return { status: "completed" };
  }
  return handler();
}

export async function invokeScriptSyncUnpatched(
  override?: ScriptEditorHostActions["syncUnpatchedScript"],
): Promise<ScriptEditorActionResult> {
  const handler = override ?? registeredHostActions.syncUnpatchedScript;
  if (!handler) {
    return invokeScriptApplyToScene();
  }
  return handler();
}

export function invokeScriptReviewUnpatched(
  override?: ScriptEditorHostActions["reviewUnpatchedInScript"],
): void {
  const handler = override ?? registeredHostActions.reviewUnpatchedInScript;
  if (handler) {
    handler();
    return;
  }
  const firstItem = scriptEditorStore.getSnapshot().unpatchedItems[0];
  if (firstItem?.span) {
    scriptEditorStore.requestJumpToLocation({
      byteStart: firstItem.span.start,
      byteEnd: firstItem.span.end,
      line: firstItem.line ?? undefined,
      focusEditor: true,
      source: "inspector",
    });
  }
}

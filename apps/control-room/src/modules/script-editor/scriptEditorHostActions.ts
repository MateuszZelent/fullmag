"use client";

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
}

export interface ScriptAnalyzeActionInput {
  readonly source: string;
  readonly bufferRevision: number;
  readonly cursorByteOffset: number;
}

export interface ScriptEditorHostActions {
  readonly applyToScene?: (
    input: ScriptApplyActionInput,
  ) => Promise<ScriptEditorActionResult> | ScriptEditorActionResult;
  readonly saveToDisk?: (
    input: ScriptSaveActionInput,
  ) => Promise<ScriptEditorActionResult> | ScriptEditorActionResult;
  readonly requestAnalyze?: (
    input: ScriptAnalyzeActionInput,
  ) => Promise<void> | void;
}

let registeredHostActions: ScriptEditorHostActions = {};

/**
 * Registers the active workspace's API-backed script actions (`apply`, `save`,
 * `analyze`). Returns a cleanup callback that unregisters only if this handler
 * object is still active.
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
  });
}

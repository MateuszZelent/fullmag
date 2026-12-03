import type { CommandContext } from "../commands/commandTypes";

export type StudyComputeScriptAction =
  | "apply_script_and_compute"
  | "discard_script_edits";

export interface StudyComputeDraftBlockDetail {
  readonly kind: "geometry" | "inspector" | "scriptBuffer" | "transition";
  readonly reason: string;
  readonly actions?: readonly StudyComputeScriptAction[];
}

export function studyComputeDraftBlockDetail(
  context: CommandContext,
): StudyComputeDraftBlockDetail | null {
  const scope = context.sessionScopeKey ?? null;
  const objectEdit = context.objectEditSession;
  if (objectEdit?.hasPendingWrite(scope)) {
    return {
      kind: "geometry",
      reason: "Wait for the pending geometry change before starting Compute.",
    };
  }
  if (objectEdit?.hasActiveGesture(scope)) {
    return {
      kind: "geometry",
      reason: "Finish the active geometry edit before starting Compute.",
    };
  }
  const draft = objectEdit?.getSnapshot();
  if (draft?.dirty && draft.identity?.sessionScopeKey === scope) {
    return {
      kind: "geometry",
      reason: "Apply or discard geometry changes before starting Compute.",
    };
  }

  const forms = context.pendingForms?.getTransitionSnapshot();
  if (forms?.scriptBufferApplyingOwnerCount) {
    return {
      kind: "scriptBuffer",
      reason: "Wait for Python script edits to finish applying before starting Compute.",
    };
  }
  if (forms?.computeApplyingOwnerCount) {
    return {
      kind: "inspector",
      reason: "Wait for the Inspector save to finish before starting Compute.",
    };
  }
  if (forms?.guarded || forms?.preparing) {
    return {
      kind: "transition",
      reason: "Wait for the workspace change to finish before starting Compute.",
    };
  }
  if (forms?.scriptBufferDirtyOwnerCount) {
    return {
      kind: "scriptBuffer",
      reason:
        "Python script buffer has unapplied edits (BUFFER_AHEAD). Choose Apply Script & Compute or Discard Script Edits before starting Compute.",
      actions: ["apply_script_and_compute", "discard_script_edits"],
    };
  }
  if (forms?.computeDirtyOwnerCount) {
    return {
      kind: "inspector",
      reason: "Apply or discard pending Inspector changes before starting Compute.",
    };
  }
  return null;
}

export function studyComputeDraftBlockedReason(context: CommandContext): string | null {
  return studyComputeDraftBlockDetail(context)?.reason ?? null;
}

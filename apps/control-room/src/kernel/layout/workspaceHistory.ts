import { toastStore } from "@/shared/ui/toastStore";
import type { KernelApi } from "../types";

/** A popstate is delivered after the browser moved. Keep an index independent of the model undo stack. */
export function historyPosition(state: unknown): number | null {
  const index = (state as { fullmagPosition?: unknown } | null)?.fullmagPosition;
  return typeof index === "number" && Number.isSafeInteger(index) ? index : null;
}

export function pendingNavigationBlocked(kernel: KernelApi): boolean {
  const snapshot = kernel.pendingForms?.getTransitionSnapshot?.();
  if (!snapshot || (!snapshot.computeApplyingOwnerCount && !snapshot.computeDirtyOwnerCount &&
      !snapshot.guarded && !snapshot.preparing)) return false;
  toastStore.notify({
    variant: "warning", source: "inspector", dedupeKey: "navigation:pending",
    title: "Navigation paused",
    description: snapshot.computeApplyingOwnerCount || snapshot.guarded || snapshot.preparing
      ? "Wait for the current change to finish, then try again."
      : "Apply or discard your pending edits before leaving this view.",
  });
  return true;
}

/** Uncovering the same mounted session preserves the draft behind Home or a preview. */
export function sessionSwitchBlocked(
  kernel: KernelApi,
  activeSessionId: string | null | undefined,
  targetSessionId: string,
): boolean {
  return targetSessionId !== activeSessionId && pendingNavigationBlocked(kernel);
}

/** Never push a replacement for a cancelled traverse. That would erase the Forward entries. */
export function historyReturnDelta(accepted: number, incoming: number | null) {
  return incoming === null ? 0 : accepted - incoming;
}

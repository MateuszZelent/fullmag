import type { PendingFormRegistry } from "./PendingFormRegistry";

type UnloadGuardTarget = Pick<Window, "addEventListener" | "removeEventListener">;

/**
 * Asks before a reload or a closed tab discards unapplied Inspector or script
 * edits. Live viewport edits are already applied, so they never ask. The
 * listener exists only while there is something to lose: a permanent
 * `beforeunload` handler can keep the page out of the back/forward cache.
 */
export function installPendingFormUnloadGuard(
  pendingForms: Pick<PendingFormRegistry, "getTransitionSnapshot" | "subscribe">,
  target: UnloadGuardTarget = window,
): () => void {
  const warn = (event: BeforeUnloadEvent) => {
    event.preventDefault();
    // Older WebKit webviews ignore preventDefault here.
    event.returnValue = true;
  };
  let armed = false;
  const setArmed = (next: boolean) => {
    if (next === armed) return;
    armed = next;
    if (next) target.addEventListener("beforeunload", warn);
    else target.removeEventListener("beforeunload", warn);
  };
  const sync = () => {
    const { computeApplyingOwnerCount, computeDirtyOwnerCount } = pendingForms.getTransitionSnapshot();
    setArmed(computeDirtyOwnerCount > 0 || computeApplyingOwnerCount > 0);
  };
  const unsubscribe = pendingForms.subscribe(sync);
  sync();
  return () => {
    unsubscribe();
    setArmed(false);
  };
}

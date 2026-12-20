interface ScopedViewTransitionHandle {
  ready?: Promise<unknown>;
}

type ElementWithScopedViewTransition = HTMLElement & {
  startViewTransition: (updateDOM: () => void) => ScopedViewTransitionHandle;
};

/**
 * Runs a DOM state update inside an element-scoped View Transition when the
 * browser supports `Element.prototype.startViewTransition` and the user has
 * not requested reduced motion.
 *
 * Strictly avoids `document.startViewTransition()` so external fixed headers,
 * open popovers, and concurrent component transitions remain unblocked.
 */
export function runScopedViewTransition(
  scopeEl: HTMLElement | null,
  updateDOM: () => void,
): void {
  if (!scopeEl) {
    updateDOM();
    return;
  }

  const prefersReducedMotion =
    typeof window !== "undefined" &&
    typeof window.matchMedia === "function" &&
    window.matchMedia("(prefers-reduced-motion: reduce)").matches;

  if (prefersReducedMotion) {
    updateDOM();
    return;
  }

  const supportsScopedTransition =
    typeof Element !== "undefined" &&
    "startViewTransition" in Element.prototype &&
    typeof (scopeEl as Partial<ElementWithScopedViewTransition>).startViewTransition ===
      "function";

  if (!supportsScopedTransition) {
    updateDOM();
    return;
  }

  const transition = (scopeEl as ElementWithScopedViewTransition).startViewTransition(
    () => {
      updateDOM();
    },
  );
  transition?.ready?.catch?.(() => {});
}

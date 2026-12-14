"use client";

export const TOAST_EXIT_FAILSAFE_MS = 450;

let cachedDisplayTransitionSupport: boolean | undefined;

/**
 * SSR-safe feature check for the native HTML Popover API (`popover="manual"`).
 * Checks `Object.hasOwn(HTMLElement.prototype, "popover")` per Modern Web Guidance.
 */
export function supportsNativePopover(): boolean {
  return (
    typeof HTMLElement !== "undefined" &&
    Object.hasOwn(HTMLElement.prototype, "popover")
  );
}

/**
 * Runtime DOM probe for discrete `display` transition support.
 *
 * `CSS.supports("transition-behavior", "allow-discrete")` alone returns `true`
 * in Firefox 129+ despite Firefox bug 1882408 (display still snaps to `none`).
 * The inline `!important` shorthand also overrides `base.css`'s global
 * `prefers-reduced-motion: reduce` `transition-duration: 0.01ms !important` rule.
 *
 * Evaluated lazily once `document.body` exists so early calls in SSR or `<head>`
 * do not permanently cache `false`.
 */
export function canTransitionDisplay(): boolean {
  if (cachedDisplayTransitionSupport !== undefined) {
    return cachedDisplayTransitionSupport;
  }

  if (
    typeof window === "undefined" ||
    typeof document === "undefined" ||
    !document.body ||
    !window.CSS?.supports?.("transition-behavior", "allow-discrete")
  ) {
    return false;
  }

  const probe = document.createElement("div");
  probe.style.cssText =
    "transition: display 1s allow-discrete !important; display: block;";
  document.body.appendChild(probe);
  void window.getComputedStyle(probe).display;
  probe.style.display = "none";
  cachedDisplayTransitionSupport =
    window.getComputedStyle(probe).display === "block";
  probe.remove();

  return cachedDisplayTransitionSupport;
}

/**
 * True only when the browser supports animating elements out of the top layer
 * cleanly (`overlay: auto` plus actual discrete `display` transitions).
 */
export function supportsTopLayerExit(): boolean {
  if (typeof window === "undefined") {
    return false;
  }
  return (
    Boolean(window.CSS?.supports?.("overlay", "auto")) && canTransitionDisplay()
  );
}

/**
 * SSR-safe reduced-motion media query check.
 */
export function prefersReducedMotion(): boolean {
  if (
    typeof window === "undefined" ||
    typeof window.matchMedia !== "function"
  ) {
    return false;
  }
  return window.matchMedia("(prefers-reduced-motion: reduce)").matches;
}

/**
 * Awaits active CSS transitions/animations on a closing toast element before
 * calling `onComplete`, with immediate completion when reduced-motion is active
 * or no animations are running and a bounded failsafe timeout (`450ms`).
 *
 * Returns a cancellation callback for React effect cleanup.
 */
export function runToastExitTransition(
  el: Element | null,
  onComplete: () => void,
  failsafeMs: number = TOAST_EXIT_FAILSAFE_MS,
): () => void {
  if (
    !el ||
    prefersReducedMotion() ||
    typeof el.getAnimations !== "function"
  ) {
    onComplete();
    return () => {};
  }

  let animations: Animation[] = [];
  try {
    animations = el.getAnimations({ subtree: true });
  } catch {
    animations = [];
  }

  if (animations.length === 0) {
    onComplete();
    return () => {};
  }

  let settled = false;
  let cancelled = false;

  const finish = () => {
    if (settled || cancelled) return;
    settled = true;
    clearTimeout(failsafeTimer);
    onComplete();
  };

  const failsafeTimer = setTimeout(finish, failsafeMs);

  void Promise.allSettled(
    animations.map((animation) => animation.finished),
  ).then(finish);

  return () => {
    cancelled = true;
    clearTimeout(failsafeTimer);
  };
}

/**
 * Test-only helper to clear the lazy `canTransitionDisplay()` probe cache.
 */
export function resetToastMotionCacheForTests(): void {
  cachedDisplayTransitionSupport = undefined;
}

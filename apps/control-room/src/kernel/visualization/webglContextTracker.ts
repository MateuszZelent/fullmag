/**
 * Lightweight live tracker for active WebGL rendering contexts mounted inside
 * Control Room / Analyze Studio viewports. Enables accurate diagnostic
 * reporting on `AnalyzeStudioHost[data-webgl-contexts]` and leak detection
 * across mount/unmount cycles.
 */

type Listener = () => void;

let activeWebglContextCount = 0;
const listeners = new Set<Listener>();

function emit(): void {
  for (const listener of listeners) {
    listener();
  }
}

export function getActiveWebglContextCount(): number {
  return activeWebglContextCount;
}

export function subscribeWebglContextCount(listener: Listener): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

/**
 * Registers an active WebGL context and returns an idempotent release function
 * safe to call from React unmount cleanup or `webglcontextlost` handlers.
 */
export function acquireWebglContextLease(): () => void {
  let released = false;
  activeWebglContextCount += 1;
  emit();
  return () => {
    if (released) return;
    released = true;
    activeWebglContextCount = Math.max(0, activeWebglContextCount - 1);
    emit();
  };
}

/** Test-only reset helper. */
export function resetWebglContextCountForTests(): void {
  activeWebglContextCount = 0;
  emit();
}

// Timeline and opt-in playback policy for the website's FullMag animation.

export const INTRO_BUILD_MS = 6800;
export const INTRO_MORPH_MS = 2200;
export const INTRO_CANVAS_END_MS = INTRO_BUILD_MS + INTRO_MORPH_MS;
export const INTRO_PREMIERE_MS = 4200;
export const INTRO_FADE_MS = 800;
export const INTRO_DURATION_MS =
  INTRO_BUILD_MS + INTRO_MORPH_MS + INTRO_PREMIERE_MS + INTRO_FADE_MS;
export const INTRO_MORPH_START_T = 10.2;
export const INTRO_GEOMETRY_END = 13.6;

/** Fresh visits open the page. A shared ?intro=1 link is an explicit request. */
export function shouldShowIntro({
  search = "",
  reducedMotion = false,
  forcedColors = false,
  fullMotion = false,
} = {}) {
  const request = new URLSearchParams(search).get("intro");
  if (request === "1" || request === "true") {
    const reduced = forcedColors || (reducedMotion && !fullMotion);
    return { show: true, forced: true, reason: reduced ? "reduced-motion" : "query-replay" };
  }
  return { show: false, forced: false, reason: request === "0" || request === "false" ? "query-disabled" : "manual-only" };
}

// Both labels are shown together; the shared renderer still reports a stage index.
export function introStageIndex() {
  return 0;
}

/**
 * Map elapsed intro time in milliseconds to the renderer timeline `t`:
 *   0..INTRO_BUILD_MS        -> 0..INTRO_MORPH_START_T (10.2)
 *   INTRO_BUILD_MS..CANVAS_END -> INTRO_MORPH_START_T..INTRO_GEOMETRY_END (13.6)
 *
 * @param {number} elapsedMs
 * @returns {number}
 */
export function introGeometryTime(elapsedMs) {
  const safeMs = Math.max(0, Number.isFinite(elapsedMs) ? elapsedMs : 0);
  if (safeMs <= INTRO_BUILD_MS) {
    return (safeMs / INTRO_BUILD_MS) * INTRO_MORPH_START_T;
  }
  if (safeMs <= INTRO_CANVAS_END_MS) {
    const u = (safeMs - INTRO_BUILD_MS) / INTRO_MORPH_MS;
    return INTRO_MORPH_START_T + u * (INTRO_GEOMETRY_END - INTRO_MORPH_START_T);
  }
  return INTRO_GEOMETRY_END;
}

/**
 * Smooth progress percentage `0..100` reaching `100` right as the Act 1A
 * mirrored comparison finishes and the disk-to-logo morph begins.
 *
 * @param {number} elapsedMs
 * @returns {number}
 */
export function introProgress(elapsedMs) {
  const safeMs = Math.max(0, Number.isFinite(elapsedMs) ? elapsedMs : 0);
  if (safeMs >= INTRO_BUILD_MS) return 100;
  const fraction = safeMs / INTRO_BUILD_MS;
  const eased = fraction < 0.86 ? fraction : 0.86 + (fraction - 0.86) * 1.0;
  return Math.max(0, Math.min(100, Math.round(eased * 100)));
}

/**
 * Resolve the active cinematic act for a given elapsed millisecond timestamp.
 *
 * @param {number} elapsedMs
 * @returns {"build" | "morph" | "premiere" | "closing"}
 */
export function introAct(elapsedMs) {
  const safeMs = Math.max(0, Number.isFinite(elapsedMs) ? elapsedMs : 0);
  if (safeMs < INTRO_BUILD_MS) return "build";
  if (safeMs < INTRO_CANVAS_END_MS) return "morph";
  if (safeMs < INTRO_CANVAS_END_MS + INTRO_PREMIERE_MS) return "premiere";
  return "closing";
}

/**
 * Clamp a single animation frame delta so tab-switch stalls or GC pauses never
 * jump past geometry or morph stages.
 *
 * @param {number | null} previousMs
 * @param {number} nowMs
 * @returns {number}
 */
export function introStepMs(previousMs, nowMs) {
  if (previousMs === null || !Number.isFinite(previousMs) || !Number.isFinite(nowMs)) {
    return 0;
  }
  return Math.max(0, Math.min(100, nowMs - previousMs));
}

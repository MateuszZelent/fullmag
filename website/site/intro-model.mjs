// Pure timing, slogan choreography, cinematic premiere credits, and first-visit
// gate for the public FullMag website startup intro.
//
// Act 1A — Build & Compare (0.0s -> 6.8s):
//   Mirrored dual-disk magnetic vortex comparison: left disk discretized with
//   a Cartesian FDM grid (cyan), right disk as its mirror reflection discretized
//   with a conforming FEM triangular mesh (magenta), separated by a vertical
//   mirror plane illustrating two independent solvers sharing one ProblemIR.
// Act 1B — Morph to Logotype (6.8s -> 9.0s):
//   The stage dims into cinema obsidian while every cyan FDM voxel and magenta
//   FEM triangle smoothly evolves vertex-for-vertex from the two mirrored disks
//   into the FullMag infinity (∞) logotype, gliding directly into the premiere
//   logo coordinates for a pixel-locked handoff.
// Act 2 — Premiere & Credits (9.0s -> 13.2s):
//   Crisp vector FullMag logo cross-dissolves in place, revealing
//   "We are pleased to introduce FullMag" and canonical authors & affiliations.
// Finale (13.2s -> 14.0s): Smooth compositor crossfade revealing the website.

export const INTRO_BUILD_MS = 6800;
export const INTRO_MORPH_MS = 2200;
export const INTRO_CANVAS_END_MS = INTRO_BUILD_MS + INTRO_MORPH_MS;
export const INTRO_PREMIERE_MS = 4200;
export const INTRO_CREDITS_DELAY_MS = 950;
export const INTRO_FADE_MS = 800;
export const INTRO_DURATION_MS =
  INTRO_BUILD_MS + INTRO_MORPH_MS + INTRO_PREMIERE_MS + INTRO_FADE_MS;
export const INTRO_MORPH_START_T = 10.2;
export const INTRO_GEOMETRY_END = 13.6;

/** @typedef {{ id: string, label: string, title: string, detail: string, startMs: number, highlight?: boolean }} IntroStage */

/** @type {readonly IntroStage[]} */
export const INTRO_STAGES = Object.freeze([
  Object.freeze({
    id: "methods",
    label: "FDM or FEM",
    title: "Finite differences or finite elements",
    detail: "Discretize the same device on a Cartesian FDM grid or a conforming FEM mesh.",
    startMs: 0,
  }),
  Object.freeze({
    id: "environment",
    label: "One environment",
    title: "One unified environment",
    detail: "Author once in Control Room or Python with one shared ProblemIR.",
    startMs: 1700,
  }),
  Object.freeze({
    id: "compute",
    label: "GPU & MPI",
    title: "CPU, GPU & multiprocessing",
    detail: "Run CUDA or MPI calculations independently on either solver backend.",
    startMs: 3450,
  }),
  Object.freeze({
    id: "compare",
    label: "Compare solvers",
    title: "Solve both. Compare directly.",
    detail: "Run the same vortex study in FDM and FEM and benchmark them side by side.",
    startMs: 5150,
    highlight: true,
  }),
]);

/** Canonical author order and institutions matching `.zenodo.json` and `authors.html`. */
export const INTRO_CREDITS = Object.freeze({
  eyebrow: "We are pleased to introduce",
  brand: "FullMag",
  tagline: "Finite-Difference & Finite-Element GPU Micromagnetics",
  authors: Object.freeze([
    "Mateusz Zelent",
    "Mateusz Gołębiewski",
    "Uladzislau Makartsou",
    "Philipp Pirro",
  ]),
  affiliations: Object.freeze([
    "RPTU Kaiserslautern-Landau · Landesforschungszentrum OPTIMAS",
    "Adam Mickiewicz University, Poznań · Faculty of Physics and Astronomy",
  ]),
});

/**
 * Determine whether the startup intro should play for the current page load.
 * Plays once per 24 hours with permission to remember the intro. A fresh
 * visitor sees it without storage; a visitor who declines can replay manually.
 * Reduced motion uses a static welcome card; the query can request full motion.
 *
 * @param {{
 *   seen?: boolean,
 *   choice?: "daily-intro" | "daily-full" | "essential-only" | null,
 *   search?: string,
 *   hash?: string,
 *   reducedMotion?: boolean,
 *   forcedColors?: boolean,
 * }} options
 * @returns {{ show: boolean, forced: boolean, reason: string }}
 */
export function shouldShowIntro({
  seen = false,
  choice = null,
  search = "",
  hash = "",
  reducedMotion = false,
  forcedColors = false,
} = {}) {
  const params = new URLSearchParams(search || "");
  const forcedValue = params.get("intro");
  if (forcedValue === "1" || forcedValue === "true") {
    return { show: true, forced: true, reason: "query-replay" };
  }
  if (forcedValue === "0" || forcedValue === "false") {
    return { show: false, forced: false, reason: "query-disabled" };
  }
  if (hash && hash !== "#top") {
    return { show: false, forced: false, reason: "hash-navigation" };
  }
  if (choice === "essential-only") {
    return { show: false, forced: false, reason: "preferences-disabled" };
  }
  if (seen) {
    return { show: false, forced: false, reason: "already-seen" };
  }
  if (forcedColors) {
    return { show: false, forced: false, reason: "forced-colors" };
  }
  if (reducedMotion && choice !== "daily-full") {
    return { show: true, forced: false, reason: "reduced-motion" };
  }
  return { show: true, forced: false, reason: "first-visit" };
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
 * Resolve the active promotional stage index `0..INTRO_STAGES.length - 1`.
 *
 * @param {number} elapsedMs
 * @returns {number}
 */
export function introStageIndex(elapsedMs) {
  const safeMs = Math.max(0, Number.isFinite(elapsedMs) ? elapsedMs : 0);
  let active = 0;
  for (let i = 0; i < INTRO_STAGES.length; i += 1) {
    if (safeMs >= INTRO_STAGES[i].startMs) active = i;
  }
  return active;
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

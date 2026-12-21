// Pure timing, slogan choreography, cinematic premiere credits, and first-visit
// gate for the public FullMag website startup intro.
//
// Act 1 (0.0s -> 7.6s): Hybrid FDM (lower Cartesian grid) + FEM (upper conforming
//   triangular mesh) nanoring assembly unifying into one coherent 3D object.
// Act 2 (7.6s -> 12.1s): Dimmed cinema screen with large FullMag hybrid logo,
//   "We are pleased to introduce FullMag", and canonical authors & affiliations.
// Finale (12.1s -> 12.9s): Smooth compositor crossfade revealing the website.

export const INTRO_STORAGE_KEY = "fullmag-intro-seen";
export const INTRO_BUILD_MS = 7600;
export const INTRO_PREMIERE_MS = 4500;
export const INTRO_CREDITS_DELAY_MS = 1550;
export const INTRO_FADE_MS = 800;
export const INTRO_DURATION_MS = INTRO_BUILD_MS + INTRO_PREMIERE_MS + INTRO_FADE_MS;
export const INTRO_GEOMETRY_END = 12.6;

/** @typedef {{ id: string, label: string, title: string, detail: string, startMs: number, unified?: boolean }} IntroStage */

/** @type {readonly IntroStage[]} */
export const INTRO_STAGES = Object.freeze([
  Object.freeze({
    id: "methods",
    label: "FDM & FEM",
    title: "Finite differences & finite elements",
    detail: "Structured Cartesian FDM grids and conforming 3D FEM meshes.",
    startMs: 0,
  }),
  Object.freeze({
    id: "environment",
    label: "One environment",
    title: "One unified environment",
    detail: "Visual Control Room and reproducible Python API sharing one ProblemIR.",
    startMs: 1850,
  }),
  Object.freeze({
    id: "compute",
    label: "GPU & MPI",
    title: "CPU, GPU & multiprocessing",
    detail: "CUDA acceleration and MPI parallelism for spin waves, switching and eigenmodes.",
    startMs: 3750,
  }),
  Object.freeze({
    id: "unified",
    label: "Unified object",
    title: "Two meshes. One coherent object.",
    detail: "FDM cells and FEM tetrahedra united in one micromagnetic platform.",
    startMs: 5650,
    unified: true,
  }),
]);

/** Canonical author order and institutions matching `.zenodo.json` and `authors.html`. */
export const INTRO_CREDITS = Object.freeze({
  eyebrow: "We are pleased to introduce",
  brand: "FullMag",
  tagline: "Hybrid FDM & FEM GPU-Accelerated Micromagnetics",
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
 * Plays automatically only on the first visit to the homepage (no hash deep
 * link, no reduced-motion/forced-colors preference), or whenever `?intro=1`
 * explicitly requests a replay.
 *
 * @param {{
 *   seen?: string | null,
 *   search?: string,
 *   hash?: string,
 *   reducedMotion?: boolean,
 *   forcedColors?: boolean,
 * }} options
 * @returns {{ show: boolean, forced: boolean, reason: string }}
 */
export function shouldShowIntro({
  seen = null,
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
  if (seen === "1") {
    return { show: false, forced: false, reason: "already-seen" };
  }
  if (forcedColors) {
    return { show: false, forced: false, reason: "forced-colors" };
  }
  if (reducedMotion) {
    return { show: false, forced: false, reason: "reduced-motion" };
  }
  return { show: true, forced: false, reason: "first-visit" };
}

/**
 * Map elapsed Act 1 time in milliseconds to the hybrid nanoring geometry
 * timeline `t` (`0 -> 12.6` across `INTRO_BUILD_MS`, ensuring full FDM + FEM
 * assembly and complete convergence into one coherent object).
 *
 * @param {number} elapsedMs
 * @returns {number}
 */
export function introGeometryTime(elapsedMs) {
  const safeMs = Math.max(0, Number.isFinite(elapsedMs) ? elapsedMs : 0);
  if (safeMs <= INTRO_BUILD_MS) {
    return (safeMs / INTRO_BUILD_MS) * INTRO_GEOMETRY_END;
  }
  const extraSeconds = (safeMs - INTRO_BUILD_MS) / 1000;
  return INTRO_GEOMETRY_END + extraSeconds;
}

/**
 * Smooth progress percentage `0..100` reaching `100` right as the unified
 * hybrid object locks together before dimming into the cinema premiere card.
 *
 * @param {number} elapsedMs
 * @returns {number}
 */
export function introProgress(elapsedMs) {
  const safeMs = Math.max(0, Number.isFinite(elapsedMs) ? elapsedMs : 0);
  const progressEndMs = INTRO_BUILD_MS - 350;
  if (safeMs >= progressEndMs) return 100;
  const u = safeMs / progressEndMs;
  const blended = u * 0.8 + (1 - (1 - u) * (1 - u)) * 0.2;
  return Math.max(0, Math.min(100, Math.round(blended * 100)));
}

/**
 * Return the active promotional stage index (`0..3`) for `elapsedMs`.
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
 * Return the active intro act: `"build"` during Act 1, `"premiere"` during
 * Act 2 (dimmed logo + "We are pleased to introduce FullMag" + authors),
 * or `"closing"` once ready for final crossfade to the website.
 *
 * @param {number} elapsedMs
 * @returns {"build" | "premiere" | "closing"}
 */
export function introAct(elapsedMs) {
  const safeMs = Math.max(0, Number.isFinite(elapsedMs) ? elapsedMs : 0);
  if (safeMs < INTRO_BUILD_MS) return "build";
  if (safeMs < INTRO_BUILD_MS + INTRO_PREMIERE_MS) return "premiere";
  return "closing";
}

/**
 * Clamp inter-frame delta to 100ms so software-rendered or low-FPS devices
 * keep wall-clock choreography intact without a background stall skipping a phase.
 *
 * @param {number | null} previous
 * @param {number} now
 * @returns {number}
 */
export function introStepMs(previous, now) {
  return previous === null ? 0 : Math.max(0, Math.min(100, now - previous));
}

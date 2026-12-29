import { test } from "node:test";
import assert from "node:assert/strict";

import {
  INTRO_BUILD_MS,
  INTRO_CANVAS_END_MS,
  INTRO_DURATION_MS,
  INTRO_FADE_MS,
  INTRO_GEOMETRY_END,
  INTRO_MORPH_MS,
  INTRO_MORPH_START_T,
  INTRO_PREMIERE_MS,
  introAct,
  introGeometryTime,
  introProgress,
  introStageIndex,
  introStepMs,
  shouldShowIntro,
} from "../site/intro-model.mjs";
import { hybridAssemblyPhase } from "../../apps/control-room/public/brand/hybrid-assembly-renderer.mjs";
import { startupFrame } from "../../apps/control-room/public/brand/session-assembly.mjs";

test("opt-in intro keeps the original 14-second timeline with a logo-only conclusion", () => {
  assert.equal(INTRO_BUILD_MS, 6800);
  assert.equal(INTRO_MORPH_MS, 2200);
  assert.equal(INTRO_PREMIERE_MS, 4200);
  assert.equal(INTRO_FADE_MS, 800);
  assert.equal(INTRO_DURATION_MS, 14000);
});

test("normal entry stays on the page and explicit intro links respect accessibility", () => {
  const manual = { show: false, forced: false, reason: "manual-only" };
  assert.deepEqual(shouldShowIntro({}), manual);
  assert.deepEqual(shouldShowIntro({ hash: "#top" }), manual);
  assert.deepEqual(shouldShowIntro({ fullMotion: true }), manual);
  assert.deepEqual(shouldShowIntro({ reducedMotion: true }), manual);
  assert.deepEqual(shouldShowIntro({ search: "?intro=0" }), {
    show: false, forced: false, reason: "query-disabled",
  });
  assert.deepEqual(shouldShowIntro({ search: "?intro=1" }), {
    show: true, forced: true, reason: "query-replay",
  });
  assert.deepEqual(shouldShowIntro({ search: "?intro=1", reducedMotion: true }), {
    show: true, forced: true, reason: "reduced-motion",
  });
  assert.equal(shouldShowIntro({ search: "?intro=1", reducedMotion: true, fullMotion: true }).reason, "query-replay");
  assert.equal(shouldShowIntro({ search: "?intro=1", forcedColors: true, fullMotion: true }).reason, "reduced-motion");
});

test("the public intro and application startup use the same geometry timeline", () => {
  for (const ms of [-50, 0, 1000, 3500, 6800, 7500, 9000, 14000, NaN, Infinity]) {
    assert.ok(Math.abs(startupFrame(ms / 1000) - introGeometryTime(ms)) < 1e-10);
  }
});

test("geometry timeline, morph phases, acts, and progress advance monotonically", () => {
  assert.equal(introGeometryTime(-50), 0);
  assert.equal(introGeometryTime(0), 0);
  assert.equal(introGeometryTime(INTRO_BUILD_MS), INTRO_MORPH_START_T);
  assert.equal(introGeometryTime(INTRO_CANVAS_END_MS), INTRO_GEOMETRY_END);
  assert.equal(introGeometryTime(INTRO_CANVAS_END_MS + 1000), INTRO_GEOMETRY_END);

  assert.equal(hybridAssemblyPhase(0.2), "Reference frame");
  assert.equal(hybridAssemblyPhase(2.2), "FDM | FEM wireframes");
  assert.equal(hybridAssemblyPhase(4.8), "Mirrored mesh build");
  assert.equal(hybridAssemblyPhase(7.4), "Vortex magnetization");
  assert.equal(hybridAssemblyPhase(9.4), "Direct solver comparison");
  assert.equal(hybridAssemblyPhase(11.4), "Evolving into FullMag");

  assert.equal(introAct(0), "build");
  assert.equal(introAct(INTRO_BUILD_MS - 1), "build");
  assert.equal(introAct(INTRO_BUILD_MS), "morph");
  assert.equal(introAct(INTRO_CANVAS_END_MS - 1), "morph");
  assert.equal(introAct(INTRO_CANVAS_END_MS), "premiere");
  assert.equal(introAct(INTRO_CANVAS_END_MS + INTRO_PREMIERE_MS), "closing");

  let prevProgress = -1;
  let prevStage = -1;
  for (let ms = 0; ms <= INTRO_BUILD_MS; ms += 100) {
    const p = introProgress(ms);
    const s = introStageIndex(ms);
    assert.ok(p >= prevProgress, `progress must not rewind at ${ms}ms`);
    assert.ok(p >= 0 && p <= 100);
    assert.ok(s >= prevStage, `stage must not rewind at ${ms}ms`);
    prevProgress = p;
    prevStage = s;
  }
  assert.equal(introProgress(0), 0);
  assert.equal(introProgress(INTRO_BUILD_MS), 100);

  assert.equal(introStepMs(null, 1000), 0);
  assert.equal(introStepMs(1000, 1016.5), 16.5);
  assert.equal(introStepMs(1000, 3500), 100);
  assert.equal(introStepMs(1000, 900), 0);
});

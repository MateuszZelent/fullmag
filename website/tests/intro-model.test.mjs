import { test } from "node:test";
import assert from "node:assert/strict";

import {
  INTRO_BUILD_MS,
  INTRO_CANVAS_END_MS,
  INTRO_CREDITS,
  INTRO_CREDITS_DELAY_MS,
  INTRO_DURATION_MS,
  INTRO_FADE_MS,
  INTRO_GEOMETRY_END,
  INTRO_MORPH_MS,
  INTRO_MORPH_START_T,
  INTRO_PREMIERE_MS,
  INTRO_STAGES,
  introAct,
  introGeometryTime,
  introProgress,
  introStageIndex,
  introStepMs,
  shouldShowIntro,
} from "../site/intro-model.mjs";
import { hybridAssemblyPhase } from "../../apps/control-room/public/brand/hybrid-assembly-renderer.mjs";
import { startupFrame } from "../../apps/control-room/public/brand/session-assembly.mjs";

test("intro choreography spans mirrored FDM|FEM comparison, disk-to-logo morph, and premiere credits", () => {
  assert.equal(INTRO_BUILD_MS, 6800);
  assert.equal(INTRO_MORPH_MS, 2200);
  assert.equal(INTRO_CANVAS_END_MS, INTRO_BUILD_MS + INTRO_MORPH_MS);
  assert.equal(INTRO_PREMIERE_MS, 4200);
  assert.equal(INTRO_FADE_MS, 800);
  assert.equal(
    INTRO_DURATION_MS,
    INTRO_BUILD_MS + INTRO_MORPH_MS + INTRO_PREMIERE_MS + INTRO_FADE_MS,
  );
  assert.ok(INTRO_CREDITS_DELAY_MS > 0 && INTRO_CREDITS_DELAY_MS < INTRO_PREMIERE_MS);
  assert.equal(INTRO_STAGES.length, 4);

  assert.match(INTRO_STAGES[0].title, /finite differences or finite elements/i);
  assert.match(INTRO_STAGES[1].title, /one .*environment/i);
  assert.match(INTRO_STAGES[2].title, /multiprocessing/i);
  assert.match(INTRO_STAGES[3].title, /compare directly/i);
  assert.equal(INTRO_STAGES[3].highlight, true);

  assert.equal(INTRO_CREDITS.eyebrow, "We are pleased to introduce");
  assert.equal(INTRO_CREDITS.brand, "FullMag");
  assert.deepEqual(INTRO_CREDITS.authors, [
    "Mateusz Zelent",
    "Mateusz Gołębiewski",
    "Uladzislau Makartsou",
    "Philipp Pirro",
  ]);
  assert.equal(INTRO_CREDITS.affiliations.length, 2);

  for (let i = 1; i < INTRO_STAGES.length; i += 1) {
    assert.ok(INTRO_STAGES[i].startMs > INTRO_STAGES[i - 1].startMs);
    assert.ok(INTRO_STAGES[i].startMs < INTRO_BUILD_MS);
  }
});

test("shouldShowIntro respects daily marker, choice and explicit replay", () => {
  assert.deepEqual(shouldShowIntro({}), {
    show: true,
    forced: false,
    reason: "first-visit",
  });
  assert.deepEqual(shouldShowIntro({ hash: "#top" }), {
    show: true,
    forced: false,
    reason: "first-visit",
  });
  assert.deepEqual(shouldShowIntro({ seen: true }), {
    show: false,
    forced: false,
    reason: "already-seen",
  });
  assert.deepEqual(shouldShowIntro({ hash: "#engines" }), {
    show: false,
    forced: false,
    reason: "hash-navigation",
  });
  assert.deepEqual(shouldShowIntro({ reducedMotion: true }), {
    show: true,
    forced: false,
    reason: "reduced-motion",
  });
  assert.deepEqual(shouldShowIntro({ choice: "essential-only" }), {
    show: false,
    forced: false,
    reason: "preferences-disabled",
  });
  assert.deepEqual(shouldShowIntro({ choice: "daily-intro", seen: false }), {
    show: true,
    forced: false,
    reason: "first-visit",
  });
  assert.deepEqual(shouldShowIntro({ choice: "daily-full", reducedMotion: true }), {
    show: true,
    forced: false,
    reason: "first-visit",
  });
  assert.deepEqual(shouldShowIntro({ forcedColors: true }), {
    show: false,
    forced: false,
    reason: "forced-colors",
  });
  assert.deepEqual(
    shouldShowIntro({
      seen: true,
      hash: "#engines",
      reducedMotion: true,
      search: "?intro=1",
    }),
    {
      show: true,
      forced: true,
      reason: "query-replay",
    },
  );
  assert.deepEqual(shouldShowIntro({ search: "?intro=0" }), {
    show: false,
    forced: false,
    reason: "query-disabled",
  });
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

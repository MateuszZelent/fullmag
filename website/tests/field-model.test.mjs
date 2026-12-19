import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { runInNewContext } from "node:vm";

const source = readFileSync(
  new URL("../site/field-model.js", import.meta.url),
  "utf8",
);
const model = runInNewContext(source + "\nFullMagFieldModel;");
const near = (actual, expected, tolerance = 1e-10) =>
  assert.ok(
    Math.abs(actual - expected) < tolerance,
    `${actual} != ${expected}`,
  );

test("gyrotropic position follows a circular harmonic trajectory with opposite senses", () => {
  for (const texture of ["skyrmion", "vortex"]) {
    let phase = model.advancePhase(texture, 0, model.orbitPeriod / 4);
    near(phase, Math.PI / 2);
    const core = model.corePosition(texture, phase);
    near(core.x, 0);
    near(core.y, (texture === "vortex" ? 1 : -1) * model.orbitRadius);
    near(Math.hypot(core.x, core.y), model.orbitRadius);
    phase = model.advancePhase(texture, phase, (3 * model.orbitPeriod) / 4);
    near(model.corePosition(texture, phase).x, model.orbitRadius);
    near(model.corePosition(texture, phase).y, 0);
  }
});

test("the out-of-plane core follows the orbit while the sample boundary remains fixed", () => {
  for (const texture of ["skyrmion", "vortex"]) {
    const phase = Math.PI / 3;
    const core = model.corePosition(texture, phase);
    const polarity = texture === "vortex" ? 1 : -1;
    const atCore = model.magnetization(texture, core.x, core.y, phase);
    near(atCore[0], 0);
    near(atCore[1], 0);
    near(atCore[2], polarity);
    const otherPhase = phase + Math.PI;
    const displacedField = model.magnetization(
      texture,
      core.x,
      core.y,
      otherPhase,
    );
    assert.ok(Math.abs(displacedField[2] - polarity) > 0.2);
    for (let index = 0; index < 32; index++) {
      const azimuth = (index * 2 * Math.PI) / 32;
      const x = model.diskRadius * Math.cos(azimuth);
      const y = model.diskRadius * Math.sin(azimuth);
      const [mx, my, mz] = model.magnetization(texture, x, y, phase);
      if (texture === "vortex") {
        near(mx * Math.cos(azimuth) + my * Math.sin(azimuth), 0);
        near(mz, 0);
      } else {
        near(mx, 0);
        near(my, 0);
        near(mz, 1);
      }
    }
  }
});

test("all animated field samples remain finite and unit normalized", () => {
  for (const texture of ["skyrmion", "vortex", "wave"]) {
    for (let phase = 0; phase < 2 * Math.PI; phase += Math.PI / 6) {
      for (let x = -1; x <= 1; x += 0.2) {
        for (let y = -1; y <= 1; y += 0.2) {
          if (Math.hypot(x, y) > model.diskRadius) continue;
          const vector = model.magnetization(texture, x, y, phase);
          assert.ok(vector.every(Number.isFinite));
          near(Math.hypot(...vector), 1);
        }
      }
    }
  }
});

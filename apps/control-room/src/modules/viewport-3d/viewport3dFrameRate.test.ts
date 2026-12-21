import { describe, expect, it } from "vitest";

import { createViewport3DFrameRateSampler, createViewport3DInteractionQuality } from "./viewport3dFrameRate";

describe("viewport frame rate", () => {
  it("reports rendered frames at a bounded cadence and drops idle gaps", () => {
    const sampler = createViewport3DFrameRateSampler();
    for (let time = 0; time < 450; time += 20) {
      expect(sampler.frame(time)).toBeNull();
    }
    expect(sampler.frame(460)).toEqual({ fps: 50, sustainedSlowdown: false });
    expect(sampler.frame(2000)).toBeNull();
    expect(sampler.frame(2020)).toBeNull();
  });

  it("keeps full detail during smooth motion and isolated stalls", () => {
    const quality = createViewport3DInteractionQuality();
    quality.update(0, 1, "auto");
    for (let time = 170; time <= 1000; time += 16) {
      expect(quality.update(time, 1, "auto")).toBe(false);
    }
  });

  it("simplifies after sustained slow rendering and restores full detail on pause or a new gesture", () => {
    const quality = createViewport3DInteractionQuality();
    for (let time = 0; time < 900; time += 50) {
      expect(quality.update(time, 1, "auto")).toBe(false);
    }
    expect(quality.update(900, 1, "auto")).toBe(true);
    // Faster preview frames must not switch back to full detail mid-gesture.
    expect(quality.update(916, 1, "auto")).toBe(true);
    expect(quality.update(932, 1, "auto")).toBe(true);
    expect(quality.update(2000, 1, "auto", false)).toBe(false);
    for (let time = 2050; time <= 2950; time += 50) {
      quality.update(time, 1, "auto");
    }
    expect(quality.update(2966, 1, "auto")).toBe(true);
    expect(quality.update(2982, 2, "auto")).toBe(false);
    expect(quality.update(2998, null, "auto")).toBe(false);
  });

  it("detects very slow motion and ignores unrelated frames of a stationary gesture", () => {
    const quality = createViewport3DInteractionQuality();
    for (let time = 0; time < 2000; time += 500) {
      expect(quality.update(time, 1, "auto")).toBe(false);
    }
    expect(quality.update(2000, 1, "auto")).toBe(true);
    expect(quality.update(3100, 1, "auto", false)).toBe(false);
    expect(quality.update(3150, 1, "auto")).toBe(false);
    for (let time = 3200; time <= 4500; time += 50) {
      expect(quality.update(time, 1, "auto", false)).toBe(false);
    }
  });

  it("counts every rendered frame when motion events arrive less frequently", () => {
    const quality = createViewport3DInteractionQuality();
    for (let frame = 0; frame < 100; frame += 1) {
      expect(quality.update(frame * 16, 1, "auto", frame % 4 === 0)).toBe(false);
    }
  });

  it("applies manual modes immediately, including when a move starts or ends", () => {
    const quality = createViewport3DInteractionQuality();
    expect(quality.update(0, null, "on")).toBe(false);
    expect(quality.update(16, "move", "on")).toBe(true);
    expect(quality.update(32, "move", "off")).toBe(false);
    expect(quality.update(48, "move", "on")).toBe(true);
    expect(quality.update(64, null, "on")).toBe(false);
  });
});

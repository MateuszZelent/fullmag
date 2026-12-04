import { describe, expect, it } from "vitest";

import {
  applyViewport3DTrimPreset,
  DEFAULT_VIEWPORT_3D_TRIM_STATE,
  isPointKeptByViewport3DTrim,
  isTargetAffectedByViewport3DTrim,
  normalizeViewport3DDynamicCameraPeelState,
  normalizeViewport3DTrimState,
  resolveViewport3DDynamicPeelRange,
  resolveViewport3DTrimBounds,
  resolveViewport3DTrimPlane,
} from "./viewport3dTrimModel";

const sphereBounds = {
  center: [0, 0, 0] as [number, number, number],
  radius: 100e-9,
  size: [200e-9, 200e-9, 200e-9] as [number, number, number],
};

describe("viewport3dTrimModel", () => {
  it("applies Half, Quarter, Octant, and Slab presets with interior caps enabled", () => {
    const halfX = applyViewport3DTrimPreset(DEFAULT_VIEWPORT_3D_TRIM_STATE, "half-x");
    expect(halfX.mode).toBe("plane");
    expect(halfX.axis).toBe("x");
    expect(halfX.position).toBe(0.5);
    expect(halfX.showCap).toBe(true);
    // +X half is removed, -X half is kept
    expect(isPointKeptByViewport3DTrim([-50e-9, 0, 0], halfX, sphereBounds)).toBe(true);
    expect(isPointKeptByViewport3DTrim([50e-9, 0, 0], halfX, sphereBounds)).toBe(false);

    const octant = applyViewport3DTrimPreset(DEFAULT_VIEWPORT_3D_TRIM_STATE, "octant");
    expect(octant.mode).toBe("corner");
    expect(octant.cornerSign).toEqual([1, -1, 1]);
    // Front (+X, -Y, +Z) octant removed; all other 7 octants kept
    expect(isPointKeptByViewport3DTrim([40e-9, -40e-9, 40e-9], octant, sphereBounds)).toBe(false);
    expect(isPointKeptByViewport3DTrim([-40e-9, -40e-9, 40e-9], octant, sphereBounds)).toBe(true);
    expect(isPointKeptByViewport3DTrim([40e-9, 40e-9, 40e-9], octant, sphereBounds)).toBe(true);
    expect(isPointKeptByViewport3DTrim([40e-9, -40e-9, -40e-9], octant, sphereBounds)).toBe(true);

    const slab = applyViewport3DTrimPreset(DEFAULT_VIEWPORT_3D_TRIM_STATE, "slab-z");
    expect(slab.mode).toBe("box");
    expect(isPointKeptByViewport3DTrim([0, 0, 0], slab, sphereBounds)).toBe(true);
    expect(isPointKeptByViewport3DTrim([0, 0, 90e-9], slab, sphereBounds)).toBe(false);
  });

  it("rotates and flips arbitrary tilt planes accurately", () => {
    const tilted = normalizeViewport3DTrimState({
      mode: "plane",
      axis: "x",
      position: 0.5,
      azimuthDeg: 45,
      elevationDeg: 0,
    });
    const plane = resolveViewport3DTrimPlane(tilted, sphereBounds);
    expect(Math.hypot(...plane.normal)).toBeCloseTo(1, 6);
    expect(plane.normal[0]).toBeCloseTo(-Math.SQRT1_2, 5);
    expect(plane.normal[1]).toBeCloseTo(-Math.SQRT1_2, 5);

    const flipped = normalizeViewport3DTrimState({ ...tilted, invert: true });
    const flippedPlane = resolveViewport3DTrimPlane(flipped, sphereBounds);
    expect(flippedPlane.normal[0]).toBeCloseTo(-plane.normal[0], 5);
    expect(flippedPlane.normal[1]).toBeCloseTo(-plane.normal[1], 5);
  });

  it("clamps boxMin/boxMax with minimum span and clamps peel fractions", () => {
    const box = normalizeViewport3DTrimState({
      mode: "box",
      boxMin: [0.9, -2, 0.5],
      boxMax: [0.8, 0.001, 2],
    });
    expect(box.boxMax[0] - box.boxMin[0]).toBeGreaterThanOrEqual(0.019);
    expect(box.boxMin[1]).toBe(0);
    expect(box.boxMax[2]).toBe(1);

    const peel = normalizeViewport3DDynamicCameraPeelState({
      enabled: true,
      depthFraction: 99,
      softnessFraction: -5,
    });
    expect(peel.depthFraction).toBe(1.5);
    expect(peel.softnessFraction).toBe(0.05);
  });

  it("computes scale-invariant Dynamic Camera Proximity Peel ranges that activate as camera approaches", () => {
    const peel = normalizeViewport3DDynamicCameraPeelState({
      enabled: true,
      mode: "depth-plane",
      depthFraction: 0.55,
      softnessFraction: 0.35,
    });

    // Far camera -> peel does not cut the object yet
    const farRange = resolveViewport3DDynamicPeelRange({
      bounds: sphereBounds,
      cameraPosition: [0, 0, 500e-9],
      cameraForward: [0, 0, -1],
      peel,
    });
    expect(farRange.active).toBe(false);

    // Approaching camera -> peel activates with smooth near..far fade band
    const nearRange = resolveViewport3DDynamicPeelRange({
      bounds: sphereBounds,
      cameraPosition: [0, 0, 210e-9],
      cameraForward: [0, 0, -1],
      peel,
    });
    expect(nearRange.active).toBe(true);
    expect(nearRange.far).toBeGreaterThan(nearRange.near);

    // Scale invariance: scaling scene + camera by 1e6 scales near & far identically
    const scaledRange = resolveViewport3DDynamicPeelRange({
      bounds: {
        center: [0, 0, 0],
        radius: sphereBounds.radius * 1e6,
        size: [200e-3, 200e-3, 200e-3],
      },
      cameraPosition: [0, 0, 210e-3],
      cameraForward: [0, 0, -1],
      peel,
    });
    expect(scaledRange.near / nearRange.near).toBeCloseTo(1e6, 2);
    expect(scaledRange.far / nearRange.far).toBeCloseTo(1e6, 2);
  });

  it("scopes trim and peel to the selected object when scope is 'selected'", () => {
    const trim = normalizeViewport3DTrimState({ mode: "plane", scope: "selected" });
    const peel = normalizeViewport3DDynamicCameraPeelState({ enabled: true, scope: "selected" });
    expect(
      isTargetAffectedByViewport3DTrim({
        objectId: "sphere-1",
        selectedObjectId: "sphere-1",
        trim,
        peel,
      }),
    ).toEqual({ trimActive: true, peelActive: true, cutOpen: true });
    expect(
      isTargetAffectedByViewport3DTrim({
        objectId: "layer-2",
        selectedObjectId: "sphere-1",
        trim,
        peel,
      }),
    ).toEqual({ trimActive: false, peelActive: false, cutOpen: false });

    const otherBounds = {
      center: [10e-9, 0, 0] as [number, number, number],
      radius: 20e-9,
      size: [40e-9, 40e-9, 40e-9] as [number, number, number],
    };
    expect(
      resolveViewport3DTrimBounds({
        sceneBounds: sphereBounds,
        selectedBounds: otherBounds,
        scope: "selected",
      }),
    ).toBe(otherBounds);
    expect(
      resolveViewport3DTrimBounds({
        sceneBounds: sphereBounds,
        selectedBounds: otherBounds,
        scope: "scene",
      }),
    ).toBe(sphereBounds);
  });

  it("sweeps Y-axis cut plane continuously without mirror jump when tilted", () => {
    const untitled = resolveViewport3DTrimPlane(
      normalizeViewport3DTrimState({
        mode: "plane",
        axis: "y",
        position: 0.25,
        azimuthDeg: 0,
      }),
      sphereBounds,
    );
    const slightlyTilted = resolveViewport3DTrimPlane(
      normalizeViewport3DTrimState({
        mode: "plane",
        axis: "y",
        position: 0.25,
        azimuthDeg: 1,
      }),
      sphereBounds,
    );
    expect(untitled.sweepAxis).toEqual([0, 1, 0]);
    expect(untitled.point[1]).toBeCloseTo(-50e-9, 12);
    expect(Math.abs(slightlyTilted.point[1] - untitled.point[1])).toBeLessThan(2e-9);
    expect(slightlyTilted.sweepAxis[1]).toBeGreaterThan(0.99);
  });
});

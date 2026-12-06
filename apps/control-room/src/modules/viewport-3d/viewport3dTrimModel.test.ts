import { describe, expect, it } from "vitest";

import {
  applyViewport3DTrimPreset,
  DEFAULT_VIEWPORT_3D_TRIM_STATE,
  isPointKeptByViewport3DTrim,
  isTargetAffectedByViewport3DTrim,
  normalizeViewport3DDynamicCameraPeelState,
  normalizeViewport3DTrimState,
  resolveViewport3DDynamicPeelRange,
  resolveViewport3DTrimAxisAlignedPlanarSlice,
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

  it("preserves exact nanometer thickness on ultra-thin 1000x1000x4nm bilayers without Z-extent inflation", () => {
    const thinBilayerBounds = {
      center: [0, 0, 2e-9] as [number, number, number],
      radius: Math.hypot(500e-9, 500e-9, 2e-9),
      size: [1000e-9, 1000e-9, 4e-9] as [number, number, number],
    };
    const bottomPlane = resolveViewport3DTrimPlane(
      normalizeViewport3DTrimState({ mode: "plane", axis: "z", position: 0 }),
      thinBilayerBounds,
    );
    const midPlane = resolveViewport3DTrimPlane(
      normalizeViewport3DTrimState({ mode: "plane", axis: "z", position: 0.5 }),
      thinBilayerBounds,
    );
    const topPlane = resolveViewport3DTrimPlane(
      normalizeViewport3DTrimState({ mode: "plane", axis: "z", position: 1 }),
      thinBilayerBounds,
    );
    expect(bottomPlane.point[2]).toBeCloseTo(0, 15);
    expect(midPlane.point[2]).toBeCloseTo(2e-9, 15);
    expect(topPlane.point[2]).toBeCloseTo(4e-9, 15);
  });

  it("drives Dynamic Camera Peel via orthographicViewSpan in orthographic/2D projection and stays scale-invariant", () => {
    const peel = normalizeViewport3DDynamicCameraPeelState({
      enabled: true,
      mode: "depth-plane",
      depthFraction: 0.6,
      softnessFraction: 0.3,
    });
    // Wide orthographic view -> no peel yet
    const zoomedOut = resolveViewport3DDynamicPeelRange({
      bounds: sphereBounds,
      cameraForward: [0, 0, -1],
      cameraPosition: [0, 0, 500e-9],
      orthographicViewSpan: 600e-9,
      peel,
    });
    expect(zoomedOut.active).toBe(false);

    // Zoomed-in orthographic view (same fixed camera position, smaller view span) -> active peel
    const zoomedIn = resolveViewport3DDynamicPeelRange({
      bounds: sphereBounds,
      cameraForward: [0, 0, -1],
      cameraPosition: [0, 0, 500e-9],
      orthographicViewSpan: 120e-9,
      peel,
    });
    expect(zoomedIn.active).toBe(true);
    expect(zoomedIn.far).toBeGreaterThan(zoomedIn.near);

    // Zooming even closer peels deeper along view direction
    const zoomedCloser = resolveViewport3DDynamicPeelRange({
      bounds: sphereBounds,
      cameraForward: [0, 0, -1],
      cameraPosition: [0, 0, 500e-9],
      orthographicViewSpan: 60e-9,
      peel,
    });
    expect(zoomedCloser.active).toBe(true);
    expect(zoomedCloser.near).toBeGreaterThan(zoomedIn.near);

    // Scale invariance in orthographic mode (1e6 scale factor)
    const scaled = resolveViewport3DDynamicPeelRange({
      bounds: {
        center: [0, 0, 0],
        radius: sphereBounds.radius * 1e6,
        size: [200e-3, 200e-3, 200e-3],
      },
      cameraForward: [0, 0, -1],
      cameraPosition: [0, 0, 500e-3],
      orthographicViewSpan: 120e-3,
      peel,
    });
    expect(scaled.active).toBe(true);
    expect(scaled.near / zoomedIn.near).toBeCloseTo(1e6, 2);
    expect(scaled.far / zoomedIn.far).toBeCloseTo(1e6, 2);
  });

  it("normalizes _geom suffix aliases for selected-object trim scope and maps axis-aligned planes to 2D View slices", () => {
    const selectedTrim = normalizeViewport3DTrimState({
      mode: "plane",
      scope: "selected",
    });
    const peelOff = normalizeViewport3DDynamicCameraPeelState({ enabled: false });
    expect(
      isTargetAffectedByViewport3DTrim({
        objectId: "sphere_geom",
        peel: peelOff,
        selectedObjectId: "sphere",
        trim: selectedTrim,
      }).trimActive,
    ).toBe(true);
    expect(
      isTargetAffectedByViewport3DTrim({
        objectId: "sphere",
        peel: peelOff,
        selectedObjectId: "sphere_geom",
        trim: selectedTrim,
      }).trimActive,
    ).toBe(true);

    expect(
      resolveViewport3DTrimAxisAlignedPlanarSlice(
        normalizeViewport3DTrimState({ mode: "plane", axis: "x", position: 0.3 }),
      ),
    ).toEqual({ plane: "yz", positionFraction: 0.3 });
    expect(
      resolveViewport3DTrimAxisAlignedPlanarSlice(
        normalizeViewport3DTrimState({ mode: "plane", axis: "y", position: 0.6 }),
      ),
    ).toEqual({ plane: "xz", positionFraction: 0.6 });
    expect(
      resolveViewport3DTrimAxisAlignedPlanarSlice(
        normalizeViewport3DTrimState({ mode: "plane", axis: "z", position: 0.75 }),
      ),
    ).toEqual({ plane: "xy", positionFraction: 0.75 });
    // Tilted plane or octant/box mode returns null
    expect(
      resolveViewport3DTrimAxisAlignedPlanarSlice(
        normalizeViewport3DTrimState({
          mode: "plane",
          axis: "x",
          azimuthDeg: 25,
        }),
      ),
    ).toBeNull();
    expect(
      resolveViewport3DTrimAxisAlignedPlanarSlice(
        applyViewport3DTrimPreset(DEFAULT_VIEWPORT_3D_TRIM_STATE, "octant"),
      ),
    ).toBeNull();
  });
});

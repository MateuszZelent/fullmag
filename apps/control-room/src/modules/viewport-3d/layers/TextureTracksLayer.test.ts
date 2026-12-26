import { describe, expect, it } from "vitest";

import { buildTextureOverlayModel, type TextureOverlaySpec } from "@/shared/domain/analysis/textureOverlay";
import { Viewport3DResourceTracker } from "../viewport3dDiagnostics";

import {
  createTextureTracksOverlayResources,
  type TextureTracksPaletteColors,
} from "./TextureTracksLayer";

const COLORS: TextureTracksPaletteColors = {
  accent: "rgb(137, 180, 250)",
  accentStrong: "rgb(203, 166, 247)",
  danger: "rgb(243, 139, 168)",
  wire: "rgb(166, 173, 200)",
};

function buildSpec(sampleCount: number, withPbcSeam = false): TextureOverlaySpec {
  const samples = Array.from({ length: sampleCount }, (_, idx) => {
    const crossed = withPbcSeam && idx >= Math.floor(sampleCount / 2);
    const u = crossed ? (idx - Math.floor(sampleCount / 2)) * 4e-9 + 4e-9 : 80e-9 + idx * 4e-9;
    return {
      trackId: "core-1",
      timeS: idx * 1e-9,
      wrappedUvM: [u, 50e-9] as const,
      imageShift: [crossed ? 1 : 0, 0] as const,
      velocityUvMS: [12, 0] as const,
      polarity: -1 as const,
      radiusM: 10e-9,
    };
  });

  return {
    overlayId: `ov-${sampleCount}`,
    sourceId: "live:mon-1",
    support: {
      plane: "xy",
      originM: [0, 0, 0],
      periodicAxes: withPbcSeam ? ["u"] : [],
      periodicBoundsUvM: withPbcSeam ? [0, 100e-9, 0, 100e-9] : null,
    },
    tracks: [
      { trackId: "core-1", samples },
      {
        trackId: "core-2",
        samples: [
          {
            trackId: "core-2",
            timeS: 0,
            wrappedUvM: [30e-9, 25e-9],
            velocityUvMS: [-10, 0],
            polarity: 1,
            radiusM: 8e-9,
          },
        ],
      },
    ],
  };
}

describe("TextureTracksLayer 3D instanced markers, incremental line buffers, and resource disposal", () => {
  it("updates line buffers incrementally in-place without reallocating within capacity and splits PBC seams cleanly", () => {
    const resources = createTextureTracksOverlayResources(16);

    const model4 = buildTextureOverlayModel(buildSpec(4, false))!;
    resources.update(model4, COLORS);
    expect(resources.markerInstancedMesh.count).toBe(2);
    // 4 contiguous points => 3 segment pairs => 6 vertices
    expect(resources.trailLines.getActiveVertexCount()).toBe(6);
    expect(resources.trailLines.getReallocationCount()).toBe(0);

    // Advance to 8 samples with a PBC seam crossing at sample 4:
    // Segment 1 has 4 points (3 pairs), Segment 2 has 4 points (3 pairs) => 6 pairs (12 vertices, NOT 7 pairs!)
    const model8Pbc = buildTextureOverlayModel(buildSpec(8, true))!;
    expect(model8Pbc.hasPbcBreaks).toBe(true);
    resources.update(model8Pbc, COLORS);
    expect(resources.trailLines.getActiveVertexCount()).toBe(12);
    expect(resources.trailLines.getReallocationCount()).toBe(0);

    resources.dispose();
  });

  it("grows buffer capacity geometrically when exceeded and releases 100% of tracked Three.js resources across 30 scene switches", () => {
    const tracker = new Viewport3DResourceTracker();

    for (let cycle = 0; cycle < 30; cycle += 1) {
      const resources = createTextureTracksOverlayResources(4);
      tracker.track("geometry", resources.trailLines.geometry, { owner: `cycle-${cycle}` });
      tracker.track("material", resources.trailLines.material, { owner: `cycle-${cycle}` });
      tracker.track("geometry", resources.auxiliaryLines.geometry, { owner: `cycle-${cycle}` });
      tracker.track("material", resources.auxiliaryLines.material, { owner: `cycle-${cycle}` });
      tracker.track("geometry", resources.markerGeometry, { owner: `cycle-${cycle}` });
      tracker.track("material", resources.markerMaterial, { owner: `cycle-${cycle}` });

      // Exceed initial capacity (128 vertices) with 180 samples => 358 vertices
      const largeModel = buildTextureOverlayModel(buildSpec(180, false))!;
      resources.update(largeModel, COLORS, tracker);
      expect(resources.trailLines.getReallocationCount()).toBeGreaterThanOrEqual(1);
      expect(resources.trailLines.getActiveVertexCount()).toBe(358);

      resources.dispose(tracker);
    }

    const counts = tracker.getSnapshot();
    expect(counts.geometries).toBe(0);
    expect(counts.materials).toBe(0);
  });

  it("re-parents a fresh InstancedMesh inside persistent markersGroup when marker count grows from 4 to 40 (>32)", () => {
    const tracker = new Viewport3DResourceTracker();
    const resources = createTextureTracksOverlayResources(32);
    tracker.track("geometry", resources.trailLines.geometry, { owner: "grow-test" });
    tracker.track("material", resources.trailLines.material, { owner: "grow-test" });
    tracker.track("geometry", resources.auxiliaryLines.geometry, { owner: "grow-test" });
    tracker.track("material", resources.auxiliaryLines.material, { owner: "grow-test" });
    tracker.track("geometry", resources.markerGeometry, { owner: "grow-test" });
    tracker.track("material", resources.markerMaterial, { owner: "grow-test" });

    const buildMultiCoreSpec = (coreCount: number): TextureOverlaySpec => ({
      overlayId: `multi-${coreCount}`,
      sourceId: "live:lattice",
      support: { plane: "xy", originM: [0, 0, 0] },
      tracks: Array.from({ length: coreCount }, (_, idx) => ({
        trackId: `lat-${idx}`,
        samples: [
          {
            trackId: `lat-${idx}`,
            timeS: 0,
            wrappedUvM: [idx * 10e-9, 20e-9] as const,
            polarity: (idx % 2 === 0 ? 1 : -1) as 1 | -1,
            radiusM: 8e-9,
          },
        ],
      })),
    });

    const initialMesh = resources.markerInstancedMesh;
    expect(resources.markersGroup.children).toEqual([initialMesh]);

    resources.update(buildTextureOverlayModel(buildMultiCoreSpec(4))!, COLORS, tracker);
    expect(resources.markerCapacity).toBe(32);
    expect(resources.markerInstancedMesh).toBe(initialMesh);
    expect(resources.markerInstancedMesh.count).toBe(4);
    expect(resources.markersGroup.children).toEqual([initialMesh]);

    // Grow from 4 to 40 markers (>32 initial capacity)
    resources.update(buildTextureOverlayModel(buildMultiCoreSpec(40))!, COLORS, tracker);
    expect(resources.markerCapacity).toBe(64);
    expect(resources.markerInstancedMesh).not.toBe(initialMesh);
    expect(resources.markerInstancedMesh.count).toBe(40);
    expect(resources.markersGroup.children).toHaveLength(1);
    expect(resources.markersGroup.children[0]).toBe(resources.markerInstancedMesh);

    resources.dispose(tracker);
    expect(resources.markersGroup.children).toHaveLength(0);
    expect(tracker.getSnapshot().geometries).toBe(0);
    expect(tracker.getSnapshot().materials).toBe(0);
  });
});

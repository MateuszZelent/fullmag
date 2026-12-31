import { describe, expect, it, vi } from "vitest";

import {
  buildTextureOverlayModel,
  cellIndexToSectionUv,
  compactTextureLabel,
  hitTestTextureMarker2D,
  renderTextureOverlay2DToCanvas,
  screenPxToSectionUv,
  sectionUvToScreenPx,
  sectionUvToWorld3D,
  selectNonOverlappingLabelIndices,
  type TextureOverlaySpec,
  type TextureOverlayThemePalette,
  type TextureSupportTransform,
  world3DToSectionUv,
} from "./textureOverlay";

const TEST_PALETTE: TextureOverlayThemePalette = {
  accent: "var(--fm-analyze-accent)",
  polarityPositive: "var(--fm-accent)",
  polarityNegative: "var(--fm-danger)",
  polarityNeutral: "var(--fm-text-secondary)",
  selectedStroke: "var(--fm-chart-mauve)",
  contourStroke: "var(--fm-chart-teal)",
  ringStroke: "var(--fm-border-control)",
  labelBackground: "var(--fm-bg-overlay)",
  labelText: "var(--fm-text-primary)",
  labelBorder: "var(--fm-border-default)",
};

describe("textureOverlay coordinate transforms, PBC breaks, and Canvas2D drawing", () => {
  it("shortens generated hashes only for display and preserves authored names", () => {
    expect(compactTextureLabel("trk_6ca7dadd0ac65be8")).toBe("6ca7da");
    expect(compactTextureLabel("Vortex B")).toBe("Vortex B");
    expect(compactTextureLabel("trk_xy")).toBe("trk_xy");
  });
  it("round-trips section (u, v) <-> 3D world across xy, xz, and yz planes with origin, slice offset, and rotation", () => {
    for (const plane of ["xy", "xz", "yz"] as const) {
      const support: TextureSupportTransform = {
        plane,
        originM: [10e-9, -20e-9, 5e-9],
        sliceOffsetM: 3.5e-9,
        rotationRad: Math.PI / 7,
        worldCoordScale: 1e6,
      };
      const u = 42e-9;
      const v = -17e-9;
      const world = sectionUvToWorld3D(u, v, support);
      const back = world3DToSectionUv(world[0], world[1], world[2], support);

      expect(back.uM).toBeCloseTo(u, 15);
      expect(back.vM).toBeCloseTo(v, 15);
      expect(Math.abs(back.normalOffsetM)).toBeLessThan(1e-18);
    }

    // Cell-centered FDM indexing
    const [cu, cv] = cellIndexToSectionUv(10, 20, [2e-9, 2e-9], [-50e-9, -50e-9]);
    expect(cu).toBeCloseTo(-50e-9 + 10.5 * 2e-9, 16);
    expect(cv).toBeCloseTo(-50e-9 + 20.5 * 2e-9, 16);
  });

  it("projects section (u, v) <-> CSS pixels accurately within < 1 px and respects crop bounds & hit-testing", () => {
    const viewport: readonly [number, number, number, number] = [0, 200e-9, 0, 100e-9];
    const canvas = { width: 800, height: 400 };
    const crop: readonly [number, number, number, number] = [20e-9, 180e-9, 10e-9, 90e-9];

    const inside = sectionUvToScreenPx(50e-9, 75e-9, viewport, canvas, crop);
    expect(inside.xPx).toBeCloseTo(200, 8);
    expect(inside.yPx).toBeCloseTo(100, 8);
    expect(inside.clippedByCrop).toBe(false);

    const backUv = screenPxToSectionUv(inside.xPx, inside.yPx, viewport, canvas);
    expect(backUv[0]).toBeCloseTo(50e-9, 16);
    expect(backUv[1]).toBeCloseTo(75e-9, 16);

    const outside = sectionUvToScreenPx(10e-9, 75e-9, viewport, canvas, crop);
    expect(outside.clippedByCrop).toBe(true);

    // Hit-test within 1 CSS pixel
    const markers = [
      { trackId: "core-1", uvM: [50e-9, 75e-9] as const, radiusM: 5e-9 },
      { trackId: "core-2", uvM: [150e-9, 25e-9] as const, radiusM: 5e-9 },
    ];
    const exactUv = screenPxToSectionUv(200.6, 99.4, viewport, canvas);
    const hit = hitTestTextureMarker2D(exactUv, viewport, canvas, markers, { cropBoundsUvM: crop });
    expect(hit?.trackId).toBe("core-1");
    expect(hit!.distancePx).toBeLessThan(1);

    const missUv = screenPxToSectionUv(400, 200, viewport, canvas);
    expect(hitTestTextureMarker2D(missUv, viewport, canvas, markers)).toBeNull();
  });

  it("splits track polylines cleanly at PBC seam crossings and missing-frame gaps and guards source/revision mismatches", () => {
    const spec: TextureOverlaySpec = {
      overlayId: "ov-1",
      sourceId: "run:42",
      expectedRevision: "rev-7",
      support: {
        plane: "xy",
        originM: [0, 0, 0],
        periodicAxes: ["u"],
        periodicBoundsUvM: [0, 100e-9, 0, 100e-9],
      },
      tracks: [
        {
          trackId: "sk-1",
          samples: [
            { trackId: "sk-1", timeS: 0, wrappedUvM: [88e-9, 50e-9], imageShift: [0, 0], polarity: -1 },
            { trackId: "sk-1", timeS: 1e-9, wrappedUvM: [96e-9, 50e-9], imageShift: [0, 0], polarity: -1 },
            // Crosses PBC seam u = 100 nm -> wraps to u = 4 nm with imageShift [1, 0]
            { trackId: "sk-1", timeS: 2e-9, wrappedUvM: [4e-9, 50e-9], imageShift: [1, 0], polarity: -1 },
            { trackId: "sk-1", timeS: 3e-9, wrappedUvM: [12e-9, 50e-9], imageShift: [1, 0], polarity: -1 },
            // Missing frame at 4 ns breaks segment again
            { trackId: "sk-1", timeS: 4e-9, wrappedUvM: null, imageShift: [1, 0], polarity: -1 },
            { trackId: "sk-1", timeS: 5e-9, wrappedUvM: [28e-9, 50e-9], imageShift: [1, 0], polarity: -1 },
            { trackId: "sk-1", timeS: 6e-9, wrappedUvM: [36e-9, 50e-9], imageShift: [1, 0], polarity: -1 },
          ],
        },
      ],
    };

    // Source/revision mismatch must fail-closed (return null) so foreign overlays never bleed onto other fields
    expect(buildTextureOverlayModel(spec, { activeSourceId: "run:other", activeRevision: "rev-7" })).toBeNull();
    expect(buildTextureOverlayModel(spec, { activeSourceId: "run:42", activeRevision: "rev-stale" })).toBeNull();

    const model = buildTextureOverlayModel(spec, {
      activeSourceId: "run:42",
      activeRevision: "rev-7",
    });
    expect(model).not.toBeNull();
    expect(model!.hasPbcBreaks).toBe(true);
    expect(model!.hasGapBreaks).toBe(true);
    expect(model!.trackSegments).toHaveLength(3);
    expect(model!.trackSegments[0]!.pointsUvM).toEqual([
      [88e-9, 50e-9],
      [96e-9, 50e-9],
    ]);
    expect(model!.trackSegments[1]!.pointsUvM).toEqual([
      [4e-9, 50e-9],
      [12e-9, 50e-9],
    ]);
    expect(model!.trackSegments[2]!.pointsUvM).toEqual([
      [28e-9, 50e-9],
      [36e-9, 50e-9],
    ]);
  });

  it("culls dense overlapping labels while preserving selected cores and draws Canvas2D overlays cleanly", () => {
    const denseMarkers = Array.from({ length: 120 }, (_, i) => ({
      trackId: `t-${i}`,
      label: `#${i}`,
      uvM: [(i % 12) * 4e-9 + 10e-9, Math.floor(i / 12) * 4e-9 + 10e-9] as const,
      worldM: [0, 0, 0] as const,
      polarity: (i % 2 === 0 ? 1 : -1) as 1 | -1,
      qLocal: -1,
      radiusM: 3e-9,
      axesM: null,
      orientationRad: 0,
      uncertaintyM: 1e-9,
      velocityUvMS: [10, 0] as const,
      velocityEndWorldM: null,
      selected: i === 55,
      focused: i === 55,
      qualityCode: "ok",
    }));

    const viewport: readonly [number, number, number, number] = [0, 100e-9, 0, 100e-9];
    const kept = selectNonOverlappingLabelIndices(denseMarkers, viewport, { width: 320, height: 320 }, 38);
    expect(kept.has(55)).toBe(true);
    expect(kept.size).toBeLessThan(35);

    const mockCtx = {
      strokeStyle: "",
      fillStyle: "",
      lineWidth: 1,
      font: "",
      textBaseline: "middle" as CanvasTextBaseline,
      save: vi.fn(),
      restore: vi.fn(),
      beginPath: vi.fn(),
      moveTo: vi.fn(),
      lineTo: vi.fn(),
      arc: vi.fn(),
      ellipse: vi.fn(),
      stroke: vi.fn(),
      fill: vi.fn(),
      setLineDash: vi.fn(),
      fillRect: vi.fn(),
      strokeRect: vi.fn(),
      fillText: vi.fn(),
      measureText: vi.fn((text: string) => ({ width: text.length * 6 } as TextMetrics)),
      clip: vi.fn(),
      rect: vi.fn(),
    };

    const summary = renderTextureOverlay2DToCanvas(
      mockCtx,
      {
        overlayId: "dense",
        sourceId: "run:1",
        support: {
          plane: "xy",
          originM: [0, 0, 0],
          uAxis: [1, 0, 0],
          vAxis: [0, 1, 0],
          normal: [0, 0, 1],
          sliceOffsetM: 0,
          worldCoordScale: 1,
          cropBoundsUvM: null,
          periodicAxes: new Set(),
          periodicBoundsUvM: null,
        },
        markers: denseMarkers,
        trackSegments: [],
        contourSegmentsUvM: [{ a: [10e-9, 10e-9], b: [20e-9, 20e-9] }],
        contourSegmentsWorld: [],
        referenceRings: [{ kind: "core_radius", centerUvM: [50e-9, 50e-9], radiusM: 12e-9 }],
        orbitCurveUvM: [
          [48e-9, 50e-9],
          [52e-9, 50e-9],
        ],
        orbitInstantPointUvM: [52e-9, 50e-9],
        orbitInstantPointWorld: [52e-9, 50e-9, 0],
        hasPbcBreaks: false,
        hasGapBreaks: false,
      },
      viewport,
      { width: 320, height: 320 },
      TEST_PALETTE,
    );

    expect(summary.drawnMarkerCount).toBe(120);
    expect(summary.drawnLabelCount).toBe(kept.size);
    expect(mockCtx.ellipse).toHaveBeenCalled();
  });
});

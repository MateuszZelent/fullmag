import { readFileSync } from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vitest";

import {
  createAnalysisContextStore,
  DEFAULT_ANALYTIC_ONLY_NOTICE_MESSAGE,
} from "@/kernel/analysis/analysisContextStore";
import type {
  DecodedComplexFieldVector,
  DecodedFieldVector,
  DecodedTopology,
} from "@/kernel/api/codecs/types";
import { AnalysisFieldOverlayPhaseClock } from "@/kernel/visualization/AnalysisFieldOverlayPhaseClock";
import {
  computeModeScalarField,
  sliceComplexMode2D,
} from "@/shared/domain/analysis/modeDiagnostics";

import {
  buildSpatialSliceAndChord,
  computeAspectFittedViewport,
  computeModeSliceDifference,
  computeSharedCompareColorRange,
  DEFAULT_SPATIAL_3D_CAMERA,
  extractSurfaceTrianglesFromTopology,
  isCircularNanodiskGeometry,
  mapCanvasDragToRoiBox,
  renderModeChordCutToCanvas,
  renderModeDifferenceToCanvas,
  renderSpatialMode2DToCanvas,
  renderSpatialMode3DToCanvas,
  resolveDominantVectorComponent,
  resolveSpatialFieldDataFromPayload,
  resolveSpatialModeViewerRangeProps,
  sampleModeColorRgb,
  rotateModeVectorPhase,
  spatialFemSurfaceFromTopology,
  spatialFieldFromDecodedComplex,
  spatialRegularGridFromModeSlice2D,
  spatialRegularGridFromModeVolume3D,
  toComplexMode3DSource,
  type Canvas2DRenderSurfaceLike,
  type SpatialFemSurfaceFieldData,
  type SpatialRegularGridFieldData,
} from "./spatialModeViewerModel";

describe("FMMT v3 spatial modes", () => {
  it("uses the evaluated complex P2 sample on the curved edge and refuses mismatched support", () => {
    const cells = Uint32Array.of(0,1,2,3, 0,2,1,4);
    const markers = Uint32Array.of(1,0);
    const topology: DecodedTopology = {
      nodeCount: 5, formatVersion: 3, topologyFingerprint: "a".repeat(64), domainGenerationId: "domain-A",
      positions: Float64Array.of(0,0,0, 1,0,0, 0,1,0, 0,0,1, 0,0,-1),
      indices: cells, cellNodes: cells, cellOffsets: Uint32Array.of(0,4,8),
      cellTypes: Uint32Array.of(1,1), cellMarkers: markers, cellCount: 2,
      elementCount: 2, elementMarkers: markers, boundaryFaceCount: 0,
      boundaryFaces: new Uint32Array(), boundaryMarkers: new Uint32Array(),
      quadraticGeometry: {
        edges: Uint32Array.of(0,1, 0,2, 0,3, 0,4, 1,2, 1,3, 1,4, 2,3, 2,4),
        pointsM: Float64Array.of(
          0.5,-0.125,0, 0,0.5,0, 0,0,0.5, 0,0,-0.5,
          0.5,0.5,0, 0.5,0,0.5, 0.5,0,-0.5, 0,0.5,0.5, 0,0.5,-0.5,
        ),
      },
    };
    const field: DecodedComplexFieldVector = {
      componentCount: 3, dtype: "complex128", grid: [10, 1, 1], formatVersion: 5,
      meshTopologyHash: "sha256:" + "a".repeat(64), domainGenerationId: "domain-A",
      pointCount: 10, quantityId: "analysis:frequency-response:frequency-0000",
      valueCount: 60, values: new Float64Array(60), indexing: "explicit_node_indices",
      scopeKind: "bernstein_p2_midpoints_v1", scopeId: "sha256:" + "b".repeat(64),
      nodeIndices: Uint32Array.of(0,1,2,3, 5,6,7,9,10,12),
    };
    // Zero corner samples and 2i on the MFEM edge give i in the response.
    field.values[6 * 4 + 1] = 1;
    const sampled = spatialFieldFromDecodedComplex(field, topology);
    if (sampled.kind !== "fem-surface") throw new Error("Missing FEM surface");
    expect(sampled.positions[3 * 4 + 1]).toBe(-0.125);
    expect(sampled.vector.reX[4]).toBe(0);
    expect(sampled.vector.imX[4]).toBe(1);
    expect(sampled.midpointMapSha256).toBe(field.scopeId);
    expect(sampled.quadraticExport?.volumeCells?.cellCount).toBe(1);
    expect(sampled.triangles).toHaveLength(48);
    expect(() => spatialFieldFromDecodedComplex(field, null)).toThrow(/matching FMMT/);
    expect(() => spatialFieldFromDecodedComplex(field, { ...topology, domainGenerationId: "domain-B" }))
      .toThrow(/matching FMMT/);
    expect(() => spatialFieldFromDecodedComplex({ ...field, scopeKind: "magnetic_only" }, topology))
      .toThrow(/vertex/);
    expect(() => spatialFieldFromDecodedComplex({
      ...field, nodeIndices: Uint32Array.of(0,1,2,3, 5,6,7,8,10,12),
    }, topology)).toThrow(/complete magnetic element/);
  });

  it("keeps the active curved interface when compacting an airbox and interpolates across ±π", () => {
    const topology: DecodedTopology = {
      nodeCount: 5, formatVersion: 3,
      positions: Float64Array.of(0,0,0, 1,0,0, 0,1,0, 0,0,1, 0,0,-1),
      indices: Uint32Array.of(0,1,2,3, 0,2,1,4),
      elementCount: 2, elementMarkers: Uint32Array.of(1,0),
      boundaryFaceCount: 1, boundaryFaces: Uint32Array.of(0,1,2),
      boundaryMarkers: Uint32Array.of(23),
      quadraticGeometry: {
        edges: Uint32Array.of(0,1, 0,2, 0,3, 0,4, 1,2, 1,3, 1,4, 2,3, 2,4),
        pointsM: Float64Array.of(
          0.5,-0.125,0, 0,0.5,0, 0,0,0.5, 0,0,-0.5,
          0.5,0.5,0, 0.5,0,0.5, 0.5,0,-0.5, 0,0.5,0.5, 0,0.5,-0.5,
        ),
      },
    };
    const vector = {
      reX: [-1, -1, 1, 1, 0], imX: [0.1, -0.1, 0, 0, 0],
      reY: [0, 2, 3, 4, 0], imY: [0, 4, 6, 8, 0],
      reZ: [0, 0, 0, 0, 0], imZ: [0, 0, 0, 0, 0],
    };
    const decoded: DecodedComplexFieldVector = {
      componentCount: 3, dtype: "complex128", grid: [5, 1, 1], meshTopologyHash: "old",
      pointCount: 5, quantityId: "mode", valueCount: 30, values: new Float64Array(30),
    };
    expect(() => spatialFieldFromDecodedComplex(decoded, { ...topology, topologyFingerprint: "new" }))
      .toThrow(/different topology fingerprints/);
    const field = spatialFemSurfaceFromTopology(topology, vector, { activeNodeIndices: [0, 1, 2, 3] });
    expect(field.triangles).toHaveLength(48);
    expect(field.quadraticExport?.volumeCells?.cellNodes)
      .toEqual(Uint32Array.of(0, 1, 2, 3, 4, 7, 5, 6, 8, 9));
    expect(field.quadraticExport?.volumeCells?.cellMarkers).toEqual(Uint32Array.of(1));
    expect(field.tetIndices).toHaveLength(32);
    expect(field.tetIndices).toBe(field.tetIndices);
    expect(field.positions).toHaveLength(30);
    const middle = Array.from(field.positions).indexOf(-0.125);
    expect(middle % 3).toBe(1);
    const sample = (middle - 1) / 3;
    expect(field.vector.reX[sample]).toBe(-1);
    expect(field.vector.imX[sample]).toBe(0);
    expect(field.vector.reY[sample]).toBe(1);
    expect(field.vector.imY[sample]).toBe(2);
    expect(field.triangles.includes(sample)).toBe(true);
    expect(field.tetIndices!.includes(sample)).toBe(true);
    expect(Math.abs(Math.atan2(field.vector.imX[sample], field.vector.reX[sample]))).toBe(Math.PI);
    const full = spatialFemSurfaceFromTopology(topology, { ...vector, reX: [-1, -1, 1, 1, 2] });
    expect(full.positions).toHaveLength(42);
    expect(full.quadraticExport?.volumeCells?.cellCount).toBe(2);
    expect(full.quadraticExport?.volumeCells?.cellNodes).toHaveLength(20);
    expect(full.tetIndices).toHaveLength(64);
    expect(full.triangles).toHaveLength(12);
    expect(full.positions[16]).toBe(-0.125);
    expect(() => spatialFemSurfaceFromTopology(topology, vector, { activeNodeIndices: [0, 1, 2, 3, 3] }))
      .toThrow(/unique in-range/);
    expect(() => spatialFemSurfaceFromTopology(topology, vector, { activeNodeIndices: [0, 1, 2, 8] }))
      .toThrow(/unique in-range/);
    expect(() => spatialFemSurfaceFromTopology(topology, vector, { activeNodeIndices: [0, 1] }))
      .toThrow(/complete magnetic Tet4/i);
    expect(() => spatialFemSurfaceFromTopology(topology, { ...vector, reX: [1, 2, 3] }))
      .toThrow(/vertex samples/i);
  });
});

it("rotates the complex eigenmode to the Fourier phase reference without mutating the field", () => {
  const re = Float64Array.of(0, 3);
  const im = Float64Array.of(2, 4);
  const input = { reX: re, reY: re, reZ: re, imX: im, imY: im, imZ: im };
  const aligned = rotateModeVectorPhase(input, -Math.PI / 2);
  expect(aligned.reX[0]).toBeCloseTo(2);
  expect(aligned.imY[0]).toBeCloseTo(0);
  expect(aligned.reZ[1]).toBeCloseTo(4);
  expect(aligned.imZ[1]).toBeCloseTo(-3);
  expect(input.imX[0]).toBe(2);
});

it("keeps Auto/Sym/Man selection separate from phase and phasor render envelopes", () => {
  expect(
    resolveSpatialModeViewerRangeProps({
      representation: "phasor",
      selectedMode: "auto",
      selectedMin: null,
      selectedMax: null,
      phasorEnvelopeMax: 3.5,
    }),
  ).toEqual({
    rangeMode: "auto",
    rangeMin: null,
    rangeMax: null,
    rangeOverride: { min: -3.5, max: 3.5 },
  });

  expect(
    resolveSpatialModeViewerRangeProps({
      representation: "phasor",
      selectedMode: "symmetric",
      selectedMin: null,
      selectedMax: null,
      phasorEnvelopeMax: 3.5,
    }),
  ).toMatchObject({ rangeMode: "symmetric", rangeOverride: { min: -3.5, max: 3.5 } });

  expect(
    resolveSpatialModeViewerRangeProps({
      representation: "phasor",
      selectedMode: "manual",
      selectedMin: -2,
      selectedMax: 4,
      phasorEnvelopeMax: 3.5,
    }),
  ).toEqual({
    rangeMode: "manual",
    rangeMin: -2,
    rangeMax: 4,
    rangeOverride: null,
  });

  expect(
    resolveSpatialModeViewerRangeProps({
      representation: "phase",
      selectedMode: "auto",
      selectedMin: null,
      selectedMax: null,
    }),
  ).toMatchObject({ rangeMode: "auto", rangeOverride: { min: -Math.PI, max: Math.PI } });

  expect(
    resolveSpatialModeViewerRangeProps({
      representation: "amplitude",
      selectedMode: "symmetric",
      selectedMin: null,
      selectedMax: null,
    }),
  ).toEqual({ rangeMode: "symmetric", rangeMin: null, rangeMax: null, rangeOverride: null });
});

function createMockCanvas2D(): {
  ctx: Canvas2DRenderSurfaceLike;
  counts: { fillRect: number; fill: number; stroke: number; strokeRect: number };
} {
  const counts = { fillRect: 0, fill: 0, stroke: 0, strokeRect: 0 };
  const ctx: Canvas2DRenderSurfaceLike = {
    fillStyle: "",
    strokeStyle: "",
    lineWidth: 1,
    clearRect() {},
    fillRect() {
      counts.fillRect += 1;
    },
    strokeRect() {
      counts.strokeRect += 1;
    },
    beginPath() {},
    moveTo() {},
    lineTo() {},
    closePath() {},
    fill() {
      counts.fill += 1;
    },
    stroke() {
      counts.stroke += 1;
    },
    setLineDash() {},
    save() {},
    restore() {},
  };
  return { ctx, counts };
}

function makeFdmDiskField(nx = 16, ny = 16, modeOrder = 1): SpatialRegularGridFieldData {
  const total = nx * ny;
  const reX = new Float64Array(total);
  const imX = new Float64Array(total);
  const reY = new Float64Array(total);
  const imY = new Float64Array(total);
  const reZ = new Float64Array(total);
  const imZ = new Float64Array(total);

  for (let iy = 0; iy < ny; iy++) {
    const y = (iy / (ny - 1)) * 2 - 1;
    for (let ix = 0; ix < nx; ix++) {
      const x = (ix / (nx - 1)) * 2 - 1;
      const r = Math.hypot(x, y);
      const idx = iy * nx + ix;
      if (r <= 1.0) {
        const env = Math.cos(0.5 * Math.PI * r);
        const angle = modeOrder * Math.atan2(y, x);
        reX[idx] = env * Math.cos(angle);
        imX[idx] = env * Math.sin(angle);
        reY[idx] = -env * Math.sin(angle);
        imY[idx] = env * Math.cos(angle);
      }
    }
  }

  return {
    kind: "fdm-grid",
    nx,
    ny,
    nz: 1,
    bounds: [-50e-9, 50e-9, -50e-9, 50e-9, -5e-9, 5e-9],
    vector: { reX, imX, reY, imY, reZ, imZ },
    m0Dir: [0, 0, 1],
    circularDisk: true,
    label: "Permalloy nanodisk m=1",
    frequencyHz: 11.4e9,
  };
}

function makeFemCubeMesh(): { topology: DecodedTopology; complex: DecodedComplexFieldVector } {
  const positions = new Float64Array([
    -1, -1, -1,
    1, -1, -1,
    1, 1, -1,
    -1, 1, -1,
    -1, -1, 1,
    1, -1, 1,
    1, 1, 1,
    -1, 1, 1,
  ]);
  // 6 quad4 exterior facets in FMMT v2 CSR format
  const facetOffsets = new Uint32Array([0, 4, 8, 12, 16, 20, 24]);
  const facetNodes = new Uint32Array([
    0, 1, 2, 3,
    4, 5, 6, 7,
    0, 1, 5, 4,
    2, 3, 7, 6,
    1, 2, 6, 5,
    0, 3, 7, 4,
  ]);
  const facetTypes = new Uint32Array([2, 2, 2, 2, 2, 2]);
  const facetRoles = new Uint32Array([1, 1, 1, 1, 1, 1]);
  const topology: DecodedTopology = {
    formatVersion: 2,
    nodeCount: 8,
    positions,
    facetCount: 6,
    facetOffsets,
    facetNodes,
    facetTypes,
    facetRoles,
    boundaryFaceCount: 0,
    boundaryFaces: new Uint32Array(0),
    boundaryMarkers: new Uint32Array(0),
    elementCount: 0,
    elementMarkers: new Uint32Array(0),
    indices: new Uint32Array(0),
  };

  // Interleaved FMVP v5 complex128: [reX, imX, reY, imY, reZ, imZ] per node
  const values = new Float64Array(8 * 6);
  for (let i = 0; i < 8; i++) {
    const x = positions[3 * i]!;
    const y = positions[3 * i + 1]!;
    values[i * 6 + 0] = x;
    values[i * 6 + 1] = y;
    values[i * 6 + 2] = -y;
    values[i * 6 + 3] = x;
    values[i * 6 + 4] = 0.2 * (x + y);
    values[i * 6 + 5] = 0;
  }

  const complex: DecodedComplexFieldVector = {
    componentCount: 3,
    dtype: "complex128",
    formatVersion: 5,
    grid: [0, 0, 0],
    pointCount: 8,
    quantityId: "eigenmode_0",
    valueCount: 8 * 6,
    values,
  };

  return { topology, complex };
}

describe("SpatialModeViewerPane pure Canvas2D model & contracts (Review Focus #4)", () => {
  it("delegates Analyze 2D and Analyze 3D to the shared live field-map and viewport-3d engines cleanly", () => {
    const modelSrc = readFileSync(
      path.join(
        process.cwd(),
        "src/modules/analysis-plots/components/spatialModeViewerModel.ts",
      ),
      "utf8",
    );
    const paneSrc = readFileSync(
      path.join(
        process.cwd(),
        "src/modules/analysis-plots/components/SpatialModeViewerPane.tsx",
      ),
      "utf8",
    );
    const combined = `${modelSrc}\n${paneSrc}`;

    expect(combined).not.toMatch(/getContext\(\s*["']webgl/i);
    expect(combined).not.toContain("shadowBlur");
    expect(combined).not.toContain("shadowColor");
    expect(combined).not.toContain('[data-state="active"]');
    expect(combined).not.toMatch(/Math\.(?:min|max)\(\s*\.\.\./);
    expect(paneSrc).toContain("DEFAULT_ANALYTIC_ONLY_NOTICE_MESSAGE");
    expect(paneSrc).toContain('from "@/modules/field-map/public"');
    expect(paneSrc).toContain('from "@/modules/viewport-3d/public"');
    expect(paneSrc).toContain("<StandalonePlanarFieldViewer");
    expect(paneSrc).toContain("<StandaloneFieldViewport3D");
    expect(paneSrc.match(/rangeOverride=\{viewerRangeProps\.rangeOverride\}/g)).toHaveLength(2);
    expect(paneSrc).toContain("mode: spatialViz.rangeMode");
  });

  it("Review Focus #4: analyticOnlyNotice state clears activeResultFieldRef with exact non-blocking message", () => {
    const store = createAnalysisContextStore();
    store.setAnalyticOnlyNotice(true);
    const snap = store.get();
    expect(snap.activeResultFieldRef).toBeNull();
    expect(snap.analyticOnlyNotice).toBe(true);
    expect(snap.analyticOnlyNoticeMessage).toBe(
      "No simulated spatial eigenmode for this point — showing analytic model",
    );
    expect(snap.analyticOnlyNoticeMessage).toBe(DEFAULT_ANALYTIC_ONLY_NOTICE_MESSAGE);
  });

  it("keeps FDM support gaps in interpolated slices, chord traces and zero crossing counts", () => {
    const zeros = new Float64Array(10);
    const field: SpatialRegularGridFieldData = {
      kind: "fdm-grid", nx: 5, ny: 1, nz: 2,
      vector: {
        reX: [1, 1, 0, -1, 1, 3, 0, 3, -1, 1],
        imX: zeros, reY: zeros, imY: zeros, reZ: zeros, imZ: zeros,
      },
      supportMask: Uint8Array.of(1, 1, 0, 1, 1, 1, 0, 1, 1, 1),
    };
    const source = toComplexMode3DSource(field);
    const mid = sliceComplexMode2D(source, "xy", 0.5);
    expect(Array.from(mid.occupancyMask)).toEqual([1, 0, 0, 1, 1]);
    expect(Array.from(mid.vector.reX)).toEqual([2, 0, 0, -1, 1]);
    expect(Array.from(sliceComplexMode2D(source, "xz").occupancyMask)).toEqual(Array.from(field.supportMask!));
    expect(Array.from(sliceComplexMode2D(source, "yz", 0.5).occupancyMask)).toEqual([0, 1]);
    const { slice, chord } = buildSpatialSliceAndChord(field, "xy", 0, "u", 0.5, 0, 48, { component: "x" });
    expect(Array.from(slice.occupancyMask)).toEqual([1, 1, 0, 1, 1]);
    expect(chord.zeroCrossings).toBe(1);

    // All three traces restart at the far side of the gap, at the original x position.
    const { ctx } = createMockCanvas2D();
    const starts: number[] = [];
    ctx.moveTo = (x) => { starts.push(x); };
    renderModeChordCutToCanvas(ctx, chord, 116, 72);
    expect(starts).toEqual([8, 8, 83, 8, 83, 8, 83]);

    const unmasked = toComplexMode3DSource({ ...field, supportMask: undefined });
    expect(Array.from(sliceComplexMode2D(unmasked, "xy", 0).occupancyMask)).toEqual([1, 1, 1, 1, 1]);
    const truncated = toComplexMode3DSource({ ...field, supportMask: Uint8Array.of(1) });
    expect(() => sliceComplexMode2D(truncated)).toThrow(/mask length/);

    const square = {
      ...makeFdmDiskField(4, 4), circularDisk: undefined, label: "Mode 1",
      supportMask: Uint8Array.of(0, 1, 1, 0, 1, 1, 1, 1, 1, 1, 1, 1, 0, 1, 1, 0),
    };
    expect(isCircularNanodiskGeometry(square, sliceComplexMode2D(toComplexMode3DSource(square)))).toBe(false);
  });

  it("reconstructs complex transverse channels in the recorded frame", () => {
    const volume = {
      nx: 1, ny: 1, nz: 1, focus_frequency_hz: 5e9, cell_size_m: [1, 1, 1] as [number, number, number],
      components: ["e1", "e2"], re: [1, 0], im: [0, 1],
    };
    const rotated = spatialRegularGridFromModeVolume3D({ ...volume, m0_dir: [1, 0, 0] }).vector;
    expect(rotated.reX[0]).toBeCloseTo(0);
    expect(rotated.reY[0]).toBeCloseTo(1);
    expect(rotated.imZ[0]).toBeCloseTo(1);
    const polar = spatialRegularGridFromModeVolume3D({ ...volume, m0_dir: [0, 0, 1] }).vector;
    expect(polar.reY[0]).toBeCloseTo(-1);
    expect(polar.imX[0]).toBeCloseTo(1);
    const slice = spatialRegularGridFromModeSlice2D({
      nx: 1, ny: 1, focus_frequency_hz: 5e9, component: "transverse_2", m0_dir: [1, 0, 0],
      amplitude: [2], phase: [-Math.PI / 2],
    });
    expect(slice.vector.imZ[0]).toBeCloseTo(-2);
    expect(slice.vector.reZ[0]).toBeCloseTo(0);
    for (const m0_dir of [undefined, [0, 0, 0], [NaN, 0, 0]]) {
      expect(resolveSpatialFieldDataFromPayload({ ...volume, m0_dir })).toBeNull();
    }
    for (const components of [["e3", "e2"], ["mx", "e2"], ["x", "mx"]]) {
      expect(resolveSpatialFieldDataFromPayload({ ...volume, components, m0_dir: [1, 0, 0] })).toBeNull();
    }
  });

  it("renders regular FDM/Zarr 2D slice, Marching Squares nodal lines, 1D chord cut, and all 4 scalar representations", () => {
    const fdm = spatialRegularGridFromModeSlice2D({
      nx: 12,
      ny: 12,
      focus_frequency_hz: 9.8e9,
      component: "mx",
      amplitude: Array.from({ length: 144 }, (_, i) => {
        const x = (i % 12) / 11 - 0.5;
        return Math.abs(Math.sin(Math.PI * 2 * x));
      }),
      phase: Array.from({ length: 144 }, (_, i) => ((i % 12) < 6 ? 0 : Math.PI)),
    });

    const { slice, chord } = buildSpatialSliceAndChord(fdm, "xy", 0.5, "u", 0.5, 0);
    expect(slice.nu).toBe(12);
    expect(slice.nv).toBe(12);
    expect(chord.coords.length).toBe(12);
    expect(chord.zeroCrossings).toBeGreaterThanOrEqual(1);

    for (const repr of ["amplitude", "phase", "phasor", "chirality"] as const) {
      const { ctx, counts } = createMockCanvas2D();
      const summary = renderSpatialMode2DToCanvas(ctx, slice, {
        width: 320,
        height: 240,
        representation: repr,
        phaseRad: 0.4,
        showNodes: true,
        showArrows: true,
        chordAxis: "u",
        chordFraction: 0.5,
        roiBox: [2, 8, 3, 9],
      });
      expect(summary.drawnCells).toBe(144);
      expect(summary.nodalSegmentCount).toBeGreaterThan(0);
      expect(counts.fillRect).toBeGreaterThan(144);
      expect(counts.stroke).toBeGreaterThan(0);
      expect(counts.strokeRect).toBe(1);
    }

    const chordMock = createMockCanvas2D();
    renderModeChordCutToCanvas(chordMock.ctx, chord, 320, 76);
    expect(chordMock.counts.stroke).toBeGreaterThanOrEqual(4);

    // Amplitude-masked twilight fades zero-amplitude nodes cleanly to backdrop
    const maskedZero = sampleModeColorRgb(0.5, "twilight", 0, [17, 17, 27]);
    expect(maskedZero).toEqual([17, 17, 27]);
  });

  it("renders Z-sorted Canvas2D Analyze 3D for BOTH regular FDM grids and unstructured FEM FMMT v2 / FMVP v5 surface meshes", () => {
    // 1. Regular FDM grid
    const fdm = makeFdmDiskField(16, 16, 1);
    const fdmMock = createMockCanvas2D();
    const fdmSummary = renderSpatialMode3DToCanvas(fdmMock.ctx, fdm, {
      width: 360,
      height: 280,
      representation: "phasor",
      phaseRad: 0.5,
      camera: DEFAULT_SPATIAL_3D_CAMERA,
      clipAxis: "z",
      clipFraction: 1.0,
      showWireframe: true,
    });
    expect(fdmSummary.kind).toBe("fdm-grid");
    expect(fdmSummary.drawnTriangles).toBe(15 * 15 * 2);
    expect(fdmMock.counts.fill).toBe(fdmSummary.drawnTriangles);
    expect(fdmMock.counts.stroke).toBe(fdmSummary.drawnTriangles);

    // 2. Unstructured FEM FMMT v2 (quad4 exterior facets) + FMVP v5 complex128
    const { topology, complex } = makeFemCubeMesh();
    const extracted = extractSurfaceTrianglesFromTopology(topology);
    // 6 quad4 faces -> 12 triangles -> 36 indices
    expect(extracted.length).toBe(36);

    const femField = spatialFieldFromDecodedComplex(complex, topology, {
      label: "FEM cube mode",
      frequencyHz: 14.2e9,
    }) as SpatialFemSurfaceFieldData;
    expect(femField.kind).toBe("fem-surface");
    expect(femField.triangles.length).toBe(36);

    const femMock = createMockCanvas2D();
    const femSummary = renderSpatialMode3DToCanvas(femMock.ctx, femField, {
      width: 360,
      height: 280,
      representation: "phase",
      phaseRad: 0.25,
      camera: DEFAULT_SPATIAL_3D_CAMERA,
      clipAxis: "z",
      clipFraction: 1.0,
      showWireframe: false,
    });
    expect(femSummary.kind).toBe("fem-surface");
    expect(femSummary.totalSourceTriangles).toBe(12);
    expect(femSummary.drawnTriangles).toBe(12);
    expect(femMock.counts.fill).toBe(12);
  });

  it("enforces strict 1:1 square viewport box (width === height) for circular nanodisks in Analyze 2D and Mode A vs B", () => {
    const modeA = makeFdmDiskField(16, 16, 1);
    const modeB = makeFdmDiskField(16, 16, 2);
    const sliceA = sliceComplexMode2D(toComplexMode3DSource(modeA), "xy", 0.5);
    const sliceB = sliceComplexMode2D(toComplexMode3DSource(modeB), "xy", 0.5);

    expect(isCircularNanodiskGeometry(modeA, sliceA)).toBe(true);

    // Non-square host canvas (420x220) MUST still produce strict width === height box!
    const box = computeAspectFittedViewport(420, 220, 100e-9, 100e-9, true, 10);
    expect(box.width).toBe(box.height);
    expect(box.width).toBe(200);

    const diff = computeModeSliceDifference(sliceA, sliceB, "phasor", 0);
    expect(diff.maxAbsDiff).toBeGreaterThan(0);

    const diffMock = createMockCanvas2D();
    const diffViewport = renderModeDifferenceToCanvas(diffMock.ctx, diff, {
      width: 300,
      height: 180,
      forceSquare: true,
    });
    expect(diffViewport.width).toBe(diffViewport.height);
  });

  it("maps Space -> Plot ROI drag to valid clamped [x0, x1, y0, y1] cell coordinates", () => {
    const viewport = { x: 20, y: 10, width: 200, height: 200 };
    // Drag across middle 50% of a 32x32 grid
    const roi = mapCanvasDragToRoiBox([70, 60], [170, 160], viewport, 32, 32);
    expect(roi).toEqual([8, 24, 8, 24]);

    // Tiny accidental click (< 4px) returns null
    expect(mapCanvasDragToRoiBox([70, 60], [72, 61], viewport, 32, 32)).toBeNull();

    // Drag outside canvas clamps cleanly to [0, nx] and [0, ny]
    const full = mapCanvasDragToRoiBox([-10, -10], [400, 400], viewport, 16, 16);
    expect(full).toEqual([0, 16, 0, 16]);
  });

  it("drives harmonic phasor updates imperatively via AnalysisFieldOverlayPhaseClock without throwing", () => {
    const clock = new AnalysisFieldOverlayPhaseClock();
    const fdm = makeFdmDiskField(10, 10, 1);
    const slice = sliceComplexMode2D(toComplexMode3DSource(fdm), "xy", 0.5);
    let framesDrawn = 0;

    const unsub = clock.subscribe(() => {
      const { ctx } = createMockCanvas2D();
      renderSpatialMode2DToCanvas(ctx, slice, {
        width: 160,
        height: 160,
        representation: "phasor",
        phaseRad: clock.uniform.value,
        showNodes: true,
        showArrows: false,
        forceSquare: true,
      });
      framesDrawn += 1;
    });

    clock.setLivePhaseRad(0.5);
    clock.setLivePhaseRad(1.0);
    clock.setLivePhaseRad(1.5);
    expect(framesDrawn).toBe(3);

    unsub();
    clock.clearLivePhase(0);
    expect(framesDrawn).toBe(3);
  });

  it("resolves saved StudyStageResult FDM and FEM payloads with support masking for Analyze 3D", () => {
    const fdmPayload = {
      kind: "saved-study-stage-result" as const,
      label: "relax-1 · case-0 · step 12",
      topology: null,
      support: { nodeCount: 2, bits: new Uint8Array([0b01]) },
      magnetization: new Float64Array([0, 0, 1, 0, 1, 0]),
      state: {
        project_id: "p1",
        artifact_id: "a1",
        artifact_sha256: "a".repeat(64),
        source: {
          run_id: "r1",
          task_id: "t1",
          step_id: "relax-1",
          case_id: "case-0",
          attempt_id: "att-1",
          ownership_epoch: 1,
        },
        domain_generation_id: "b".repeat(64),
        topology_fingerprint: "c".repeat(64),
        step: 12,
        time_s: 1e-9,
        sample_count: 2,
        support_available: true,
        geometry: {
          kind: "fdm" as const,
          grid_cells: [2, 1, 1] as [number, number, number],
          cell_size_m: [5e-9, 5e-9, 5e-9] as [number, number, number],
          origin_m: [0, 0, 0] as [number, number, number],
        },
      },
    };
    const fdmField = resolveSpatialFieldDataFromPayload(fdmPayload);
    expect(fdmField?.kind).toBe("fdm-grid");
    if (fdmField?.kind === "fdm-grid") {
      expect(fdmField.bounds).toEqual([0, 10e-9, 0, 5e-9, 0, 5e-9]);
      expect(fdmField.vector.reZ[0]).toBe(1);
      // Inactive cell masked out by saved support bitmask
      expect(fdmField.vector.reY[1]).toBe(0);
    }

    const { topology } = makeFemCubeMesh();
    const femPayload = {
      kind: "saved-study-stage-result" as const,
      label: "relax-fem · case-0 · step 7",
      topology,
      support: { nodeCount: 8, bits: new Uint8Array([0xff]) },
      magnetization: new Float64Array(8 * 3).fill(0.5),
      state: {
        ...fdmPayload.state,
        step: 7,
        sample_count: 8,
        geometry: { kind: "fem" as const, node_count: 8, element_count: 1 },
      },
    };
    const femField = resolveSpatialFieldDataFromPayload(femPayload);
    expect(femField?.kind).toBe("fem-surface");
    if (femField?.kind === "fem-surface") {
      expect(femField.triangles.length).toBe(36);
      expect(femField.vector.reX[0]).toBe(0.5);
    }

    // Missing FEM topology must surface an explicit error instead of fabricating a regular grid
    expect(() =>
      resolveSpatialFieldDataFromPayload({
        ...femPayload,
        topology: null,
      }),
    ).toThrow(/topology is unavailable/i);
  });

  it("enforces physical coordinate matching in Mode A vs B difference and culls interior multilayer faces", () => {
    const makeGridSlice = (x0: number, x1: number, val: number) =>
      sliceComplexMode2D(
        {
          kind: "grid3d",
          nx: 4,
          ny: 4,
          nz: 1,
          bounds: [x0, x1, 0, 40e-9, 0, 5e-9],
          vector: {
            reX: new Float64Array(16).fill(val),
            imX: new Float64Array(16),
            reY: new Float64Array(16),
            imY: new Float64Array(16),
            reZ: new Float64Array(16),
            imZ: new Float64Array(16),
          },
        },
        "xy",
        0.5,
      );

    const sliceA = makeGridSlice(0, 40e-9, 1);
    const sliceDisjoint = makeGridSlice(100e-9, 140e-9, 2);
    const disjointDiff = computeModeSliceDifference(sliceA, sliceDisjoint, "phasor", 0, [0, 0, 1], {
      component: "x",
      phasorConvention: "exp_minus_i_omega_t",
    });
    expect(disjointDiff.compatible).toBe(false);
    expect(disjointDiff.overlapCellCount).toBe(0);
    expect(Number.isNaN(disjointDiff.rmsDiff)).toBe(true);

    const sliceOverlap = makeGridSlice(20e-9, 60e-9, 0.25);
    const partialDiff = computeModeSliceDifference(sliceA, sliceOverlap, "phasor", 0, [0, 0, 1], {
      component: "x",
      phasorConvention: "exp_minus_i_omega_t",
    });
    expect(partialDiff.compatible).toBe(true);
    expect(partialDiff.overlapCellCount).toBe(8);
    expect(partialDiff.rmsDiff).toBeCloseTo(0.75, 6);

    // Two 2x2x1 layers: each active cell has 4 exterior faces (top, bottom, 2 outer sides) = 16 quads/layer => 32 quads => 192 indices
    const multilayerPayload = {
      kind: "saved-study-stage-result" as const,
      label: "multilayer-saf · case-0 · step 0",
      topology: null,
      support: null,
      magnetization: new Float64Array(8 * 3).fill(1),
      state: {
        schema_version: 1,
        stage_id: "relax",
        case_index: 0,
        step: 0,
        time_s: 0,
        sample_count: 8,
        geometry: {
          kind: "fdm_multilayer" as const,
          layers: [
            {
              layer_id: "bottom",
              grid_cells: [2, 2, 1] as [number, number, number],
              cell_size_m: [5e-9, 5e-9, 2e-9] as [number, number, number],
              origin_m: [0, 0, 0] as [number, number, number],
              value_offset: 0,
              value_count: 4,
            },
            {
              layer_id: "top",
              grid_cells: [2, 2, 1] as [number, number, number],
              cell_size_m: [5e-9, 5e-9, 2e-9] as [number, number, number],
              origin_m: [0, 0, 4e-9] as [number, number, number],
              value_offset: 4,
              value_count: 4,
            },
          ],
        },
        field_order: "xyz" as const,
        value_dtype: "float64" as const,
        components_per_sample: 3,
      },
    };
    const multiField = resolveSpatialFieldDataFromPayload(multilayerPayload);
    expect(multiField?.kind).toBe("fem-surface");
    if (multiField?.kind === "fem-surface") {
      expect(multiField.triangles.length).toBe(192);
      expect(multiField.positions.length).toBe(32 * 4 * 3);
    }
  });

  it("maps TrajectoryModeSlice2D physical cell sizes + component channel and builds 3D vector SpatialRegularGrid from TrajectoryModeVolume3D", () => {
    // mx-only 2D slice preserves exact cell_size_m and routes amplitude to reX/imX (not hardcoded reZ)
    const sliceMx = spatialRegularGridFromModeSlice2D({
      nx: 4,
      ny: 2,
      focus_frequency_hz: 8.5e9,
      amplitude: [1, 2, 3, 4, 2, 1, 2, 3],
      phase: [0, 0, 0, 0, 0, 0, 0, 0],
      cell_size_m: [20e-9, 10e-9, 5e-9],
      component: "mx",
    });
    expect(sliceMx.bounds?.[1]).toBeCloseTo(80e-9, 12);
    expect(sliceMx.bounds?.[3]).toBeCloseTo(20e-9, 12);
    expect(resolveDominantVectorComponent(sliceMx)).toBe("x");

    // 3D multi-component mode volume maps directly into SpatialRegularGridFieldData with nz > 1
    const volField = spatialRegularGridFromModeVolume3D({
      focus_frequency_hz: 12.4e9,
      nx: 2,
      ny: 2,
      nz: 2,
      cell_size_m: [5e-9, 5e-9, 5e-9],
      components: ["mx", "my", "mz"],
      re: Array.from({ length: 8 * 3 }, (_, idx) => (idx % 3 === 1 ? 2.5 : 0.1)),
      im: Array(8 * 3).fill(0),
    });
    expect(volField.nz).toBe(2);
    expect(volField.vector.reY.length).toBe(8);
    expect(resolveDominantVectorComponent(volField)).toBe("y");

    // Payload resolver prefers mode_volumes_3d over mode_slice_2d when both exist
    const resolved = resolveSpatialFieldDataFromPayload(
      {
        mode_slice_2d: {
          nx: 2,
          ny: 2,
          focus_frequency_hz: 12.4e9,
          amplitude: [1, 1, 1, 1],
          phase: [0, 0, 0, 0],
        },
        mode_volumes_3d: [
          {
            focus_frequency_hz: 12.4e9,
            nx: 2,
            ny: 2,
            nz: 2,
            cell_size_m: [5e-9, 5e-9, 5e-9],
            components: ["mx", "my", "mz"],
            re: Array(8 * 3).fill(0.5),
            im: Array(8 * 3).fill(0),
          },
        ],
      },
      null,
    );
    expect(resolved?.kind).toBe("fdm-grid");
    if (resolved?.kind === "fdm-grid") {
      expect(resolved.nz).toBe(2);
    }
  });

  it("extracts and compacts only the active magnetic subdomain from a shared-domain FEM airbox mesh", () => {
    // Shared-domain mesh: 1 magnetic tet (marker 1, nodes 0..3) surrounded by 1 airbox tet (marker 0, nodes 0,1,2,4)
    // Exterior facets (role=1) only lie on the airbox shell — without subdomain filtering, 3D renders the airbox instead of the sample.
    const positions = new Float32Array([
      0, 0, 0, // 0 (magnetic)
      1e-6, 0, 0, // 1 (magnetic)
      0, 1e-6, 0, // 2 (magnetic)
      0, 0, 2e-9, // 3 (magnetic)
      0, 0, -2e-6, // 4 (airbox-only node far below film)
    ]);
    const topology = {
      formatVersion: 2,
      nodeCount: 5,
      positions,
      cellCount: 2,
      cellOffsets: new Uint32Array([0, 4, 8]),
      cellNodes: new Uint32Array([0, 1, 2, 3, 0, 1, 2, 4]),
      cellTypes: new Uint8Array([1, 1]),
      cellMarkers: new Uint32Array([1, 0]),
      elementMarkers: new Uint32Array([1, 0]),
      indices: new Uint32Array([0, 1, 2, 3, 0, 1, 2, 4]),
      facetCount: 1,
      facetOffsets: new Uint32Array([0, 3]),
      facetNodes: new Uint32Array([0, 1, 4]),
      facetRoles: new Uint8Array([1]),
    };
    // Mode payload only carries the 4 magnetic nodes via nodeIndices
    const complex = {
      formatVersion: 5,
      dtype: "complex128" as const,
      pointCount: 4,
      nComp: 3,
      grid: [0, 0, 0] as [number, number, number],
      nodeIndices: new Uint32Array([0, 1, 2, 3]),
      values: new Float64Array([
        1, 0, 0, 0, 0, 0,
        2, 0, 0, 0, 0, 0,
        3, 0, 0, 0, 0, 0,
        4, 0, 0, 0, 0, 0,
      ]),
    };

    const result = resolveSpatialFieldDataFromPayload(
      { field: complex, topology },
      null,
    );
    expect(result).not.toBeNull();
    expect(result?.kind).toBe("fem-surface");
    if (result?.kind === "fem-surface") {
      // Compacted strictly to the 4 magnetic nodes (excludes airbox node 4 at z = -2e-6)
      expect(result.positions.length).toBe(4 * 3);
      // Magnetic tet has 4 triangular faces -> 12 triangle indices
      expect(result.triangles.length).toBe(12);
      // Every compacted z coordinate lies within the magnetic film [0, 2e-9], never -2e-6
      for (let i = 0; i < 4; i += 1) {
        expect(result.positions[i * 3 + 2]).toBeGreaterThanOrEqual(0);
      }
      expect(result.tetIndices?.length).toBe(4);
    }
  });

  it("rejects Mode A vs B difference across mismatched slice coordinates and computes shared compare color scale", () => {
    const mkGrid = (zMin: number, zMax: number, amp: number): SpatialRegularGridFieldData => {
      const n = 2 * 2 * 2;
      return {
        kind: "fdm-grid",
        label: `z=[${zMin},${zMax}]`,
        nx: 2,
        ny: 2,
        nz: 2,
        bounds: [0, 10e-9, 0, 10e-9, zMin, zMax],
        vector: {
          reX: new Float64Array(n).fill(amp),
          imX: new Float64Array(n),
          reY: new Float64Array(n),
          imY: new Float64Array(n),
          reZ: new Float64Array(n),
          imZ: new Float64Array(n),
        },
        m0Dir: [0, 0, 1],
      };
    };

    const sliceA = sliceComplexMode2D(toComplexMode3DSource(mkGrid(0, 2e-9, 1.0)), "xy", 0.5);
    const sliceBShiftedZ = sliceComplexMode2D(toComplexMode3DSource(mkGrid(10e-9, 12e-9, 3.0)), "xy", 0.5);
    const sliceBSameZ = sliceComplexMode2D(toComplexMode3DSource(mkGrid(0, 2e-9, 3.0)), "xy", 0.5);

    const mismatchDiff = computeModeSliceDifference(sliceA, sliceBShiftedZ, "amplitude", 0, [0, 0, 1]);
    expect(mismatchDiff.compatible).toBe(false);
    expect(mismatchDiff.incompatibilityReason).toContain("z-coordinate mismatch");

    const validDiff = computeModeSliceDifference(sliceA, sliceBSameZ, "amplitude", 0, [0, 0, 1]);
    expect(validDiff.compatible).toBe(true);
    expect(validDiff.maxAbsDiff).toBeCloseTo(2.0, 6);

    const sharedRange = computeSharedCompareColorRange(sliceA, sliceBSameZ, "amplitude", 0, [0, 0, 1]);
    expect(sharedRange).not.toBeNull();
    expect(sharedRange![0]).toBe(0);
    expect(sharedRange![1]).toBeCloseTo(3.0, 6);
  });

  it("preserves continuous eigenmode phase angles (pi/4, -3pi/4) for BOTH paired real/imag slices and pre-projected view='phase' slices without collapsing to {0, pi}", () => {
    const angles = [Math.PI / 4, (-3 * Math.PI) / 4, -Math.PI / 2, (2 * Math.PI) / 3];
    const amplitudes = [1.0, 2.0, 0.5, 1.5];

    // 1. Paired (realField, imagField) complex payload -> exact atan2(im, re) & true amplitude mask
    const reValues = new Float32Array(angles.length * 3);
    const imValues = new Float32Array(angles.length * 3);
    for (let i = 0; i < angles.length; i += 1) {
      reValues[i * 3] = amplitudes[i]! * Math.cos(angles[i]!);
      imValues[i * 3] = amplitudes[i]! * Math.sin(angles[i]!);
    }
    const realField: DecodedFieldVector = {
      formatVersion: 2,
      dtype: "float32",
      nComp: 3,
      pointCount: 4,
      valueCount: 12,
      grid: [2, 2, 1],
      quantityId: "eigenmode_dm",
      values: reValues,
    };
    const imagField: DecodedFieldVector = {
      ...realField,
      values: imValues,
    };

    const complexResolved = resolveSpatialFieldDataFromPayload(
      { realField, imagField, topology: null },
      null,
    );
    expect(complexResolved).not.toBeNull();
    expect(complexResolved?.kind).toBe("fdm-grid");
    const complexPhase = computeModeScalarField(complexResolved!.vector, "phase", 0, [0, 0, 1]);
    for (let i = 0; i < angles.length; i += 1) {
      expect(complexPhase.values[i]).toBeCloseTo(angles[i]!, 5);
    }
    // Amplitude mask reflects true relative amplitudes (node 1 amp=2.0 > node 2 amp=0.5)
    expect(complexPhase.amplitudeMask[1]).toBeCloseTo(1.0, 5);
    expect(complexPhase.amplitudeMask[2]!).toBeLessThan(complexPhase.amplitudeMask[1]!);

    // 2. Single-slice pre-projected fieldView="phase" -> unit phasor (cos theta, sin theta)
    // preserves continuous angles on [-pi, pi] with uniform unit amplitude mask (never {0, pi}!)
    const phaseValues = new Float32Array(angles.length * 3);
    for (let i = 0; i < angles.length; i += 1) {
      phaseValues[i * 3] = angles[i]!;
      phaseValues[i * 3 + 1] = -angles[i]!;
      phaseValues[i * 3 + 2] = 0;
    }
    const phaseSlice: DecodedFieldVector = {
      formatVersion: 2,
      dtype: "float32",
      nComp: 3,
      pointCount: 4,
      valueCount: 12,
      grid: [2, 2, 1],
      quantityId: "eigenmode_dm",
      values: phaseValues,
    };
    const preProjectedResolved = resolveSpatialFieldDataFromPayload(
      { field: phaseSlice, fieldView: "phase", topology: null },
      null,
    );
    expect(preProjectedResolved).not.toBeNull();
    const preProjectedPhase = computeModeScalarField(
      preProjectedResolved!.vector,
      "phase",
      0,
      [0, 0, 1],
    );
    for (let i = 0; i < angles.length; i += 1) {
      expect(preProjectedPhase.values[i]).toBeCloseTo(angles[i]!, 5);
      expect(preProjectedPhase.amplitudeMask[i]).toBeCloseTo(1.0, 5);
    }
  });

  it("blocks bogus 1D FDM voxel fallback for FEM refs when topology is missing or nodeCount mismatches", () => {
    const { topology } = makeFemCubeMesh();
    const femRealSlice: DecodedFieldVector = {
      formatVersion: 2,
      dtype: "float32",
      nComp: 3,
      pointCount: 8,
      valueCount: 24,
      grid: [8, 1, 1],
      quantityId: "eigenmode_dm",
      values: new Float32Array(24).fill(0.5),
    };
    const femRef = {
      id: "fem-mode-ref",
      sourceId: "active-study:s1:r1",
      sourceKind: "eigen-mode" as const,
      discretization: "fem" as const,
      label: "FEM Mode 0",
      representation: "phasor" as const,
      showNodes: true,
      showArrows: false,
      plane: "xy" as const,
      sliceFraction: 0.5,
    };

    // Missing topology on bare or nested FEM payload MUST return null (never 1D [8,1,1] fdm-grid!)
    expect(resolveSpatialFieldDataFromPayload(femRealSlice, femRef)).toBeNull();
    expect(
      resolveSpatialFieldDataFromPayload({ field: femRealSlice, topology: null }, femRef),
    ).toBeNull();
    expect(
      resolveSpatialFieldDataFromPayload(
        { realField: femRealSlice, imagField: femRealSlice, topology: null },
        femRef,
      ),
    ).toBeNull();

    // Mismatched FEM topology nodeCount (12 vs 8 without nodeIndices) MUST also return null
    const mismatchedTopology: DecodedTopology = {
      ...topology,
      nodeCount: 12,
    };
    expect(
      resolveSpatialFieldDataFromPayload(
        { field: femRealSlice, topology: mismatchedTopology },
        femRef,
      ),
    ).toBeNull();

    // Matching FEM topology nodeCount === 8 resolves cleanly as fem-surface!
    const validFem = resolveSpatialFieldDataFromPayload(
      { realField: femRealSlice, imagField: femRealSlice, topology },
      femRef,
    );
    expect(validFem?.kind).toBe("fem-surface");
  });
});

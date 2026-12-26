import { describe, expect, it } from "vitest";

import { spatialFemSurfaceFromTopology } from "./spatialModeViewerModel";
import { useNodeBlobFileReader } from "@/shared/export-3d/__tests__/useNodeBlobFileReader";

import {
  buildSpatialMode3DExportResult,
  buildSpatialMode3DExportTargets,
  summarizeSpatialMode3DExport,
  type SpatialMode3DExportInput,
} from "./spatialModeExport";

function makeFdmRealInput(): SpatialMode3DExportInput {
  const nx = 4;
  const ny = 3;
  const nz = 2;
  const n = nx * ny * nz;
  const reX = new Float32Array(n).fill(1);
  const reY = new Float32Array(n).fill(0);
  const reZ = new Float32Array(n).fill(0);
  const zeros = new Float32Array(n);
  const scalarValues = new Float32Array(n);
  const vectorValues = new Float32Array(n * 3);
  for (let i = 0; i < n; i += 1) {
    scalarValues[i] = i / n;
    vectorValues[i * 3] = 1;
    vectorValues[i * 3 + 1] = 0.2;
    vectorValues[i * 3 + 2] = 0.1;
  }
  return {
    data: {
      kind: "fdm-grid",
      nx,
      ny,
      nz,
      bounds: [0, 20e-9, 0, 15e-9, 0, 10e-9],
      vector: { reX, imX: zeros, reY, imY: zeros, reZ, imZ: zeros },
      label: "m_final",
    },
    geometry: {
      kind: "fdm-grid",
      nx,
      ny,
      nz,
      bounds: [0, 20e-9, 0, 15e-9, 0, 10e-9],
      scalarValues,
      vectorValues,
    },
    fieldRef: null,
    quantityId: "m",
    canonicalUnit: "1",
    component: "direction",
    colormap: "direction",
    isScalarQuantity: false,
    isSavedRealField: true,
    representation: "phasor",
    phaseRad: 0,
    explicitRange: null,
    showArrows: true,
    showWireframe: false,
  };
}

function makeFemComplexEigenInput(): SpatialMode3DExportInput {
  // Single tetrahedron (4 nodes, 4 surface faces)
  const positions = new Float32Array([
    0, 0, 0,
    10e-9, 0, 0,
    0, 10e-9, 0,
    0, 0, 10e-9,
  ]);
  const triangles = new Uint32Array([
    0, 2, 1,
    0, 1, 3,
    1, 2, 3,
    2, 0, 3,
  ]);
  const tetIndices = new Uint32Array([0, 1, 2, 3]);
  const reX = new Float32Array([0.1, 0.2, 0.3, 0.4]);
  const imX = new Float32Array([0.05, -0.05, 0.1, -0.1]);
  const reY = new Float32Array([0.4, 0.3, 0.2, 0.1]);
  const imY = new Float32Array([-0.1, 0.1, -0.05, 0.05]);
  const reZ = new Float32Array([0.8, 0.7, 0.6, 0.5]);
  const imZ = new Float32Array([0.2, 0.1, -0.1, -0.2]);
  const scalarValues = new Float32Array([0.9, 0.8, 0.7, 0.6]);
  const vectorValues = new Float32Array([
    0.1, 0.4, 0.8,
    0.2, 0.3, 0.7,
    0.3, 0.2, 0.6,
    0.4, 0.1, 0.5,
  ]);
  return {
    data: {
      kind: "fem-surface",
      positions,
      triangles,
      tetIndices,
      vector: { reX, imX, reY, imY, reZ, imZ },
      label: "Kittel Mode 0",
      frequencyHz: 11.4e9,
    },
    geometry: {
      kind: "fem-surface",
      positions,
      triangles,
      scalarValues,
      vectorValues,
    },
    fieldRef: null,
    quantityId: "m_mode",
    canonicalUnit: "1",
    component: "z",
    colormap: "coolwarm",
    isScalarQuantity: false,
    isSavedRealField: false,
    representation: "phasor",
    phaseRad: 0.25,
    explicitRange: [-1, 1],
    showArrows: true,
    showWireframe: true,
  };
}

describe("spatialModeExport (Analyze 3D FDM & FEM GLB/glTF/VTU/VTU.zip export)", () => {
  useNodeBlobFileReader();

  it("keeps the original quadratic mode cell without materializing the slice subdivision", () => {
    const input = makeFemComplexEigenInput();
    const data = spatialFemSurfaceFromTopology({
      formatVersion: 3, nodeCount: 4, positions: Float64Array.of(0,0,0, 1,0,0, 0,1,0, 0,0,1),
      indices: Uint32Array.of(0,1,2,3), elementCount: 1, elementMarkers: Uint32Array.of(7),
      boundaryFaceCount: 0, boundaryFaces: new Uint32Array(), boundaryMarkers: new Uint32Array(),
      quadraticGeometry: {
        edges: Uint32Array.of(0,1, 0,2, 0,3, 1,2, 1,3, 2,3),
        pointsM: Float64Array.of(0.5,-0.125,0, 0,0.5,0, 0,0,0.5, 0.5,0.5,0, 0.5,0,0.5, 0,0.5,0.5),
      },
    }, input.data.vector);
    Object.defineProperty(data, "tetIndices", { get() { throw new Error("Unnecessary slice"); } });
    const [target] = buildSpatialMode3DExportTargets({
      ...input, data,
      geometry: {
        kind: "fem-surface", positions: data.positions, triangles: data.triangles,
        vectorValues: new Float32Array(30), scalarValues: new Float32Array(10),
      },
    }, { includeVectors: true, includeWireframe: true });
    if (target?.kind !== "fem_mesh") throw new Error("Missing FEM target");
    expect(target.volumeCells?.cellCount).toBe(1);
    expect(target.volumeCells?.cellNodes).toEqual(Uint32Array.of(0,1,2,3,4,7,5,6,8,9));
    expect(target.volumeCells?.cellMarkers).toEqual(Uint32Array.of(7));
    expect(target.positionsM[13]).toBe(-0.125);
    expect(target.geometryEdgeVertices).toHaveLength(12);
    expect(target.surfaceIndices).toHaveLength(48);
  });

  it("exports real FDM spatial field to GLB and volumetric VTU with vector data", async () => {
    const input = makeFdmRealInput();
    const summary = summarizeSpatialMode3DExport(input);
    expect(summary.hasVectors).toBe(true);
    expect(summary.canAnimate).toBe(false);
    expect(summary.discretizationLabel).toBe("FDM grid");

    const glb = await buildSpatialMode3DExportResult(input, {
      format: "glb",
      filename: "fdm-state",
      includeVectors: true,
      includeWireframe: false,
      animate: false,
    });
    expect(glb.filename).toBe("fdm-state.glb");
    expect(Array.from(glb.bytes.slice(0, 4))).toEqual([0x67, 0x6c, 0x54, 0x46]);
    expect(glb.stats.arrowCount).toBeGreaterThan(0);

    const vtu = await buildSpatialMode3DExportResult(input, {
      format: "vtu",
      filename: "fdm-state",
      includeVectors: true,
      includeWireframe: false,
      animate: false,
    });
    expect(vtu.filename).toBe("fdm-state.vtu");
    expect(vtu.text).toContain('<VTKFile type="UnstructuredGrid"');
    expect(vtu.text).toContain('NumberOfComponents="3"');
  });

  it("exports complex FEM eigenmode with phase-cycle animation in glTF and volumetric tets in VTU", async () => {
    const input = makeFemComplexEigenInput();
    const summary = summarizeSpatialMode3DExport(input);
    expect(summary.hasVectors).toBe(true);
    expect(summary.canAnimate).toBe(true);
    expect(summary.discretizationLabel).toBe("FEM mesh");

    const targets = buildSpatialMode3DExportTargets(input, {
      includeVectors: true,
      includeWireframe: true,
    });
    expect(targets).toHaveLength(1);
    expect(targets[0]?.kind).toBe("fem_mesh");
    expect(targets[0]?.field?.kind).toBe("complex");

    const gltf = await buildSpatialMode3DExportResult(input, {
      format: "gltf",
      filename: "kittel-mode-0",
      includeVectors: false,
      includeWireframe: true,
      animate: true,
    });
    expect(gltf.filename).toBe("kittel-mode-0.gltf");
    expect(gltf.stats.animationChannelCount).toBeGreaterThan(0);

    const vtuZip = await buildSpatialMode3DExportResult(input, {
      format: "vtu_zip",
      filename: "kittel-mode-0",
      includeVectors: true,
      includeWireframe: false,
      animate: true,
    });
    expect(vtuZip.filename).toBe("kittel-mode-0.vtu.zip");
    expect(Array.from(vtuZip.bytes.slice(0, 4))).toEqual([0x50, 0x4b, 0x03, 0x04]);
  });

  it("exports scalar-only fields without vectors cleanly", async () => {
    const base = makeFdmRealInput();
    const scalarInput: SpatialMode3DExportInput = {
      ...base,
      geometry: { ...base.geometry, vectorValues: null },
      isScalarQuantity: true,
      component: "magnitude",
      colormap: "viridis",
      showArrows: false,
    };
    const summary = summarizeSpatialMode3DExport(scalarInput);
    expect(summary.hasVectors).toBe(false);
    expect(summary.canAnimate).toBe(false);

    const vtu = await buildSpatialMode3DExportResult(scalarInput, {
      format: "vtu",
      filename: "scalar-energy",
      includeVectors: false,
      includeWireframe: false,
      animate: false,
    });
    expect(vtu.text).toContain('<VTKFile type="UnstructuredGrid"');
  });

  it("forces phase_rotated_real when exporting animated GLB from amplitude or phase views", async () => {
    const base = makeFemComplexEigenInput();
    for (const repr of ["amplitude", "phase"] as const) {
      const input: SpatialMode3DExportInput = {
        ...base,
        representation: repr,
      };
      const glb = await buildSpatialMode3DExportResult(input, {
        format: "glb",
        filename: `kittel-${repr}`,
        includeVectors: true,
        includeWireframe: false,
        animate: true,
      });
      expect(glb.filename).toBe(`kittel-${repr}.glb`);
      expect(Array.from(glb.bytes.slice(0, 4))).toEqual([0x67, 0x6c, 0x54, 0x46]);
      expect(glb.stats.animationChannelCount).toBeGreaterThan(0);
    }
  });
});

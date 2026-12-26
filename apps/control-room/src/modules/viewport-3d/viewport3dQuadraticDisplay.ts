import type { QuadraticGeometry } from "@/kernel/api/codecs/types";
import type { ScalarColorBuffer } from "./viewport3dFieldMapping";
import type {
  Viewport3DRenderablePart,
  Viewport3DTopologyPartRenderModel,
  Viewport3DTopologyRenderModel,
} from "./viewport3dRenderModel";
import { quadraticSurfaceIndices, quadraticWireIndices } from "./viewport3dTopologyIndexModel";

type Model = Viewport3DTopologyRenderModel;
type CornerSource = Pick<Model, "quadraticGeometry" | "nodeCount">;

// All layers share a projection for the lifetime of one immutable source.
const displayTopologies = new WeakMap<Model, Model>();
const displayPositions = new WeakMap<QuadraticGeometry, WeakMap<Float32Array, Float32Array>>();
const displaySurfaces = new WeakMap<QuadraticGeometry, WeakMap<Uint32Array, Uint32Array>>();
const displayWires = new WeakMap<QuadraticGeometry, WeakMap<Uint32Array, Uint32Array>>();
const nodalAttributes = new WeakMap<QuadraticGeometry, WeakMap<Float32Array, Float32Array>>();
const expandedAttributes = new WeakMap<QuadraticGeometry, WeakMap<Float32Array, Float32Array>>();

function cached<T extends Uint32Array | Float32Array>(
  owners: WeakMap<QuadraticGeometry, WeakMap<T, T>>,
  geometry: QuadraticGeometry,
  source: T,
  build: () => T,
): T {
  let buffers = owners.get(geometry);
  if (!buffers) {
    buffers = new WeakMap<T, T>();
    owners.set(geometry, buffers);
  }
  const hit = buffers.get(source);
  if (hit) return hit;
  const result = build();
  buffers.set(source, result);
  return result;
}

/** Shared by surface rendering and cut caps. Geometry points preserve the
 * FEM vertex prefix but never change the sample count of a field. */
export function quadraticDisplayPositions(
  positions: Float32Array,
  geometry: QuadraticGeometry,
): Float32Array {
  return cached(displayPositions, geometry, positions, () => {
    const result = new Float32Array(positions.length + geometry.pointsM.length);
    result.set(positions);
    result.set(geometry.pointsM, positions.length);
    if (result.some(value => !Number.isFinite(value))) {
      throw new Error("FMMT v3 coordinates exceed the display range");
    }
    return result;
  });
}

/** Presentation only. Solver samples, membership, projections, glyphs and
 * the worker's cached face ownership all stay in canonical corner space. */
export function quadraticDisplayTopology<T extends Viewport3DRenderablePart>(
  model: Viewport3DTopologyRenderModel<T> | null,
): Viewport3DTopologyRenderModel<T> | null {
  if (!model?.quadraticGeometry) return model;
  const existing = displayTopologies.get(model);
  if (existing) return existing as Viewport3DTopologyRenderModel<T>;
  const { quadraticGeometry: geometry, positions, nodeCount } = model;
  const { edges } = geometry;
  const surface = (source: Uint32Array) => cached(displaySurfaces, geometry, source,
    () => quadraticSurfaceIndices(source, nodeCount, edges));
  const wire = (source: Uint32Array) => cached(displayWires, geometry, source,
    () => quadraticWireIndices(source, nodeCount, edges));
  const displayPart = (
    part: Viewport3DTopologyPartRenderModel<T>,
  ): Viewport3DTopologyPartRenderModel<T> => ({
    part: part.part,
    cornerPart: part,
    fullNodeSelection: part.fullNodeSelection,
    get surfaceIndices() { return part.surfaceIndices && surface(part.surfaceIndices); },
    get edgeIndices() { return part.edgeIndices && wire(part.edgeIndices); },
    get volumeEdgeIndices() { return part.volumeEdgeIndices && wire(part.volumeEdgeIndices); },
    get surfaceNodeIndices() { return part.surfaceNodeIndices; },
    get surfaceNodeSelection() { return part.surfaceNodeSelection; },
    get surfaceTriangleCellTypes() { return part.surfaceTriangleCellTypes; },
    get surfaceTriangleFacetIndices() { return part.surfaceTriangleFacetIndices; },
    get surfaceTriangleGlobalCellOrdinals() { return part.surfaceTriangleGlobalCellOrdinals; },
  });
  const result: Viewport3DTopologyRenderModel<T> = {
    meshGenerationId: model.meshGenerationId,
    meshRevision: model.meshRevision,
    meshTopologyHash: model.meshTopologyHash,
    nodeCount,
    quadraticGeometry: geometry,
    positions: quadraticDisplayPositions(positions, geometry),
    magneticParts: model.magneticParts.map(displayPart),
    airboxParts: model.airboxParts.map(displayPart),
    get fallbackSurfaceIndices() { return surface(model.fallbackSurfaceIndices); },
    get fallbackSurfaceEdgeIndices() {
      return model.fallbackSurfaceEdgeIndices && wire(model.fallbackSurfaceEdgeIndices);
    },
    get fallbackVolumeEdgeIndices() { return wire(model.fallbackVolumeEdgeIndices); },
    get fallbackSurfaceNodeIndices() { return model.fallbackSurfaceNodeIndices; },
  };
  displayTopologies.set(model, result);
  return result;
}

export function cornerTriangle(
  topology: CornerSource | null,
  index: number | null | undefined,
): number | null | undefined {
  return topology?.quadraticGeometry && index != null ? Math.floor(index / 4) : index;
}

/** Whole-mesh faces are derived in cell order, which can differ from the
 * marked facet order. Resolve a fallback hit only on selection. */
export function quadraticFallbackFacet(
  source: Model | null,
  index: number | null | undefined,
): number | null | undefined {
  if (!source?.quadraticGeometry || index == null) return index;
  const facets = source.sectionCells?.facetNodes;
  if (!facets || index < 0) return null;
  const corners = source.fallbackSurfaceIndices;
  const offset = Math.floor(index / 4) * 3;
  if (offset + 2 >= corners.length) return null;
  const a = corners[offset], b = corners[offset + 1], c = corners[offset + 2];
  const matches = (id: number) => id === a || id === b || id === c;
  for (let i = 0; i < facets.length; i += 3) {
    if (matches(facets[i]) && matches(facets[i + 1]) && matches(facets[i + 2])) return i / 3;
  }
  return null;
}

// Same vertex order as quadraticSurfaceIndices. A projected, face-local field
// must not be averaged across a material seam or across adjacent faces.
const faceLeft =  [0, 0, 2, 0, 1, 1, 2, 1, 2, 0, 1, 2];
const faceRight = [0, 1, 0, 1, 1, 2, 0, 2, 2, 1, 2, 0];

function interpolate(
  source: Float32Array, stride: number, geometry: QuadraticGeometry, nodeCount: number,
  faceVertexCount: number | null,
): Float32Array {
  if (!source.length) return source;
  const count = faceVertexCount ?? nodeCount;
  if (source.length !== count * stride || (faceVertexCount !== null && count % 3 !== 0)) {
    throw new Error("FMMT v3 surface attribute must be corner-nodal or Tri3 face-local");
  }
  if (faceVertexCount !== null) {
    return cached(expandedAttributes, geometry, source, () => {
      const result = new Float32Array(source.length * 4);
      for (let i = 0; i < count; i += 3) {
        for (let j = 0; j < 12; j++) {
          const left = (i + faceLeft[j]) * stride;
          const right = (i + faceRight[j]) * stride;
          for (let k = 0; k < stride; k++) {
            result[(4 * i + j) * stride + k] = (source[left + k] + source[right + k]) / 2;
          }
        }
      }
      return result;
    });
  }
  return cached(nodalAttributes, geometry, source, () => {
    const { edges } = geometry;
    const result = new Float32Array((nodeCount + edges.length / 2) * stride);
    result.set(source);
    for (let i = 0; i < edges.length; i += 2) {
      const left = edges[i] * stride, right = edges[i + 1] * stride;
      for (let k = 0; k < stride; k++) {
        result[(nodeCount + i / 2) * stride + k] = (source[left + k] + source[right + k]) / 2;
      }
    }
    return result;
  });
}

/** FMVP exports vertex samples. Interpolate complex components before the
 * phase shader, keeping its live phase uniform and original range binding. */
export function quadraticDisplayColors(
  topology: CornerSource | null,
  source: ScalarColorBuffer | null,
  faceVertexCount: number | null = null,
): ScalarColorBuffer | null {
  if (!source || !topology?.quadraticGeometry) return source;
  const { quadraticGeometry: geometry, nodeCount } = topology;
  const values = (array: Float32Array, stride = 3) =>
    interpolate(array, stride, geometry, nodeCount, faceVertexCount);
  const rows = source.tensorRows;
  return {
    ...source,
    colors: values(source.colors),
    scalarValues: source.scalarValues && values(source.scalarValues, 1),
    vectorValues: source.vectorValues && values(source.vectorValues),
    complexRealValues: source.complexRealValues && values(source.complexRealValues),
    complexImagValues: source.complexImagValues && values(source.complexImagValues),
    tensorRows: rows && [values(rows[0]), values(rows[1]), values(rows[2])],
  };
}

/** A nodal displacement moves an edge point by the mean displacement,
 * retaining the edge point's original offset from the geometric chord. */
export function warpQuadraticEdges(topology: Model, warped: Float32Array): Float32Array {
  const { positions, quadraticGeometry, nodeCount } = topology;
  if (!quadraticGeometry || warped === positions) return warped;
  const { edges } = quadraticGeometry;
  for (let i = 0; i < edges.length; i += 2) {
    for (let k = 0; k < 3; k++) {
      const a = edges[i] * 3 + k, b = edges[i + 1] * 3 + k;
      const target = (nodeCount + i / 2) * 3 + k;
      warped[target] = positions[target] +
        ((warped[a] - positions[a]) + (warped[b] - positions[b])) / 2;
    }
  }
  return warped;
}

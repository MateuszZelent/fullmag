import type { LivePhaseUniform } from "@/kernel/visualization/livePhaseUniform";
import {
  buildComplexVectorGlyphsFromSegments,
  complexVectorGlyphColorRange,
  type Viewport3DComplexVectorGlyphs,
} from "./layers/complexVectorGlyphs";
import type {
  DomainMetaResource,
  UniverseResource,
} from "@/kernel/api/apiTypes";
import type {
  DecodedComplexFieldVector,
  DecodedFieldVector,
  DecodedTopology,
} from "@/kernel/api/codecs";
import {
  memoryBudgetRegistry,
  type MemoryBudgetEntry,
} from "@/kernel/performance/MemoryBudgetRegistry";
import { recordVisualizationDebugPerformanceMetric } from "@/kernel/performance/visualizationDebugPerformanceProbe";
import type { SurfaceFieldProjectionMode } from "@/kernel/visualization/ObjectVisualizationController";
import { buildAirOnlyVisualizationNodeSelection } from "@/shared/domain/mesh/visualizationNodeSelection";

import {
  buildViewport3DProjectionNodeMembership,
  buildMappedVertexScalarColors,
  buildProjectedComplexSurfaceShaderValues,
  buildSurfaceFaceScalarColors,
  buildThicknessAverageZScalarColors,
  buildVertexScalarColors,
  fieldVectorUsesDirectNodeOrder,
  type ScalarColorBuffer,
  type ScalarRange,
  type Viewport3DFieldVector,
  type Viewport3DProjectionNodeMembership,
} from "./viewport3dFieldMapping";
import { buildViewport3DVectorGlyphJobKey } from "./build-engine/viewport3dBuildJobKeys";
import {
  planViewport3DDerivedWorkItems,
  type Viewport3DDerivedWorkItem,
} from "./model/viewport3DDerivedWorkPlan";
import {
  resolveViewport3DTargetScalarRange,
  type Viewport3DTargetRenderPlan,
} from "./model/viewport3DFieldDataPlan";
import {
  summarizeViewport3DTargetDiagnostics,
  type Viewport3DTargetDiagnosticSummary,
} from "./model/viewport3DTargetDiagnostics";
import {
  resolveViewport3DTargetFieldInput,
  viewport3DTargetFieldBufferCanServeSurface,
  viewport3DTargetFieldBufferCanServeVectors,
  viewport3DTargetFieldBufferMatchesQuantity,
  type Viewport3DTargetFieldBuffer,
} from "./model/viewport3DTargetFieldBuffer";
import { resolveViewport3DFieldDomainCompatibility } from "./model/viewport3DFieldDomainCompatibility";
import { resolveViewport3DAdaptiveVectorGlyphLength } from "./model/viewport3DVectorGlyphScale";
import { buildViewport3DPhysicalGlyphColors } from "./model/viewport3DPhysicalGlyphColors";
import type { Viewport3DVisibleColorScale } from "./model/viewport3DVisibleColorScale";
import {
  buildPartSurfaceIndices as buildPartSurfaceIndicesUncached,
  buildPartSurfaceIndicesWithSupplemental as buildPartSurfaceIndicesWithSupplementalUncached,
  buildPartSurfaceEdgeIndicesWithSupplemental,
  buildPartSurfaceTriangleFacetIndicesWithSupplemental,
  buildPartVolumeEdgeIndices as buildPartVolumeEdgeIndicesUncached,
  buildTopologySurfaceIndices,
  buildTopologySurfaceEdgeIndices,
  buildTopologyVolumeEdgeIndices,
  buildUnclaimedVolumeEdgeIndices,
  uniqueSortedIndices,
  type Viewport3DPreparedPartTopologyIndices,
  type Viewport3DTopologyIndexBundle,
} from "./viewport3dTopologyIndexModel";

export {
  buildTetraSurfaceIndices,
  buildTetraVolumeEdgeIndices,
} from "./viewport3dTopologyIndexModel";

export const FULL_VIEWPORT_3D_TARGET_ID = "full";
export type { Viewport3DFieldVector } from "./viewport3dFieldMapping";

export interface Viewport3DNodeSelection {
  nodeCount?: number;
  node_count?: number;
  nodeIndices?: readonly number[];
  node_indices?: readonly number[];
  nodeStart?: number;
  node_start?: number;
}

export interface Viewport3DSurfacePart extends Viewport3DNodeSelection {
  boundary_face_count: number;
  boundary_face_indices?: readonly number[];
  boundary_face_start: number;
  element_count?: number;
  element_start?: number;
  surface_node_indices?: readonly number[] | null;
  surface_faces?: readonly (readonly number[])[];
}

export interface Viewport3DRenderablePart extends Viewport3DSurfacePart {
  id: string;
}

export interface Viewport3DBounds {
  center: [number, number, number];
  radius: number;
  size: [number, number, number];
}

export interface Viewport3DTopologyPartRenderModel<
  TPart extends Viewport3DRenderablePart = Viewport3DRenderablePart,
> {
  edgeIndices: Uint32Array | null;
  fullNodeSelection: Viewport3DNodeSelection;
  part: TPart;
  /** Present only on tessellated display parts. Picking and FMVP use this source. */
  cornerPart?: Viewport3DTopologyPartRenderModel<TPart>;
  surfaceIndices: Uint32Array | null;
  surfaceTriangleCellTypes?: Uint32Array | null;
  surfaceTriangleFacetIndices?: Uint32Array | null;
  surfaceTriangleGlobalCellOrdinals?: BigUint64Array | null;
  surfaceNodeIndices: Uint32Array | null;
  surfaceNodeSelection: Viewport3DNodeSelection | null;
  volumeEdgeIndices: Uint32Array | null;
}

export interface Viewport3DTopologyRenderModel<
  TPart extends Viewport3DRenderablePart = Viewport3DRenderablePart,
> {
  fallbackSurfaceEdgeIndices: Uint32Array | null;
  fallbackSurfaceIndices: Uint32Array;
  fallbackSurfaceNodeIndices: Uint32Array;
  fallbackVolumeEdgeIndices: Uint32Array;
  magneticParts: Array<Viewport3DTopologyPartRenderModel<TPart>>;
  airboxParts: Array<Viewport3DTopologyPartRenderModel<TPart>>;
  meshGenerationId: string | null;
  meshRevision: number | string | null;
  meshTopologyHash: string | null;
  quadraticGeometry?: DecodedTopology["quadraticGeometry"];
  sectionCells?: Pick<DecodedTopology, "cellOffsets" | "cellTypes" | "cellNodes" | "indices" | "elementMarkers" | "cellMarkers" | "facetNodes">
    & Partial<Pick<DecodedTopology, "positions">>;
  nodeCount: number;
  positions: Float32Array;
}

export function buildViewport3DRenderableMeshPartKey(
  partId: string,
  topologyModel: Pick<
    Viewport3DTopologyRenderModel,
    "meshGenerationId" | "meshRevision" | "meshTopologyHash"
  > | null,
  sessionIdentity: {
    sessionId: string;
    sessionEpoch: string;
    requestScopeEpoch: string;
  } | null | undefined,
): string {
  return JSON.stringify([
    sessionIdentity?.sessionId ?? null,
    sessionIdentity?.sessionEpoch ?? null,
    sessionIdentity?.requestScopeEpoch ?? null,
    topologyModel?.meshGenerationId ?? null,
    topologyModel?.meshRevision ?? null,
    topologyModel?.meshTopologyHash ?? null,
    partId,
  ]);
}

export const EMPTY_VIEWPORT_3D_TOPOLOGY_INDICES = new Uint32Array();
const EMPTY_VIEWPORT_3D_NODE_SELECTION: Viewport3DNodeSelection = {
  nodeIndices: [],
};

export type Viewport3DTopologyIndexState =
  | "pending"
  | "ready"
  | "unavailable";

export interface Viewport3DTopologyRenderModelOptions {
  topologyIndexBundle?: Viewport3DTopologyIndexBundle | null;
  topologyIndexState?: Viewport3DTopologyIndexState;
}

export interface Viewport3DFieldRenderModel {
  /** Accepted real/phase-projected samples, independent of enabled display layers. */
  quantityData?: { quantityId: string; pointCount: number; valueCount: number } | null;
  /**
   * Analysis overlay intent is active even while its binary payload is still
   * loading. Mesh layers use this to suppress authored magnetization previews
   * during the handoff to the analysis shader.
   */
  analysisOverlayActive?: boolean;
  /** Legacy global overlay is retained only for driven frequency response. */
  legacyResponseOverlayActive?: boolean;
  complexFieldVector: DecodedComplexFieldVector | null;
  derivedWorkItems: Viewport3DDerivedWorkItem[];
  fullVectorBuild: Viewport3DVectorBuildReference | null;
  fullVectorSegments: Float32Array | null;
  modeOverlay: Viewport3DModeFieldOverlayRenderState | null;
  partVectorBuilds: Map<string, Viewport3DVectorBuildReference | null>;
  partVectorSegments: Map<string, Float32Array | null>;
  scalarColors: ScalarColorBuffer | null;
  scalarColorsByPartAndMode: Map<string, Map<string, ScalarColorBuffer | null>>;
  scalarColorsByMode: Map<string, ScalarColorBuffer | null>;
  targetDiagnostics: Viewport3DTargetDiagnosticSummary[];
  targetPasses: Map<string, Viewport3DTargetRenderPassModel>;
  visualizationPhaseRad: number | null;
}

export interface Viewport3DModeFieldOverlayRenderState {
  phasorAmplitudeMax: number;
  phasorPhaseRad: number;
  representation: string;
}

export type Viewport3DTargetFieldBufferState =
  | "derived-global"
  | "legacy-implicit"
  | "missing"
  | "target-buffer";

export type Viewport3DTargetPassDegradation =
  | "buffer-quantity-mismatch"
  | "buffer-not-surface-capable"
  | "buffer-not-vector-capable"
  | "sampled-buffer-not-surface-capable"
  | "scalar-buffer-not-vector-capable"
  | "surface-colors-unavailable"
  | "vector-segments-unavailable";

export interface Viewport3DTargetFieldBufferSource {
  cacheResourceKey?: string | null;
  bufferId: string;
  capability: Viewport3DTargetFieldBuffer["capability"];
  component: Viewport3DTargetFieldBuffer["component"];
  consumers: readonly string[];
  currentDomainGenerationId?: string | null;
  currentMeshTopologyHash?: string | null;
  decodedFieldVector: DecodedFieldVector | null;
  fieldRevision: string | null;
  indexing?: Viewport3DTargetFieldBuffer["indexing"];
  meshTopologyHash?: string | null;
  domainGenerationId?: string | null;
  nodeIndexCount?: number | null;
  nodeIndices?: Viewport3DTargetFieldBuffer["nodeIndices"];
  pointCount: number;
  quantityId: string;
  requestId: string | null;
  resourceKey: string | null;
  sampled: boolean;
  scopeId: string | null;
  scopeKind: Viewport3DTargetFieldBuffer["scopeKind"];
  topologyRevision: string | null;
  componentCount: number;
  values: Viewport3DTargetFieldBuffer["values"];
  vectorComponentCount: number;
}

export interface Viewport3DTargetRenderPassModel {
  fieldBuffer: Viewport3DTargetFieldBufferSource | null;
  fieldBufferState: Viewport3DTargetFieldBufferState;
  surface: {
    degradation: Viewport3DTargetPassDegradation | null;
    passId: string;
    projectionMode?: SurfaceFieldProjectionMode;
    scalarColorMode: string | null;
    scalarColors: ScalarColorBuffer | null;
  };
  vectors: {
    buildReference: Viewport3DVectorBuildReference | null;
    degradation: Viewport3DTargetPassDegradation | null;
    passId: string;
    segments: Float32Array | null;
    /** Global source node for each emitted, nonzero glyph. */
    nodeIndices?: Uint32Array | null;
    glyphColors?: Float32Array | null;
    colorScale?: Viewport3DVisibleColorScale | null;
    /**
     * GPU-phased glyphs for a complex analysis field. When present, layers
     * draw these instead of `segments`, which then only carry anchors.
     */
    complexGlyphs?: Viewport3DComplexGlyphPass | null;
  };
}

export interface Viewport3DComplexGlyphPass {
  colorMode: string;
  /** Phase-independent color range in field units (explicit or envelope). */
  colorRange: ScalarRange | null;
  glyphs: Viewport3DComplexVectorGlyphs;
  palette: string | null;
  phase: Viewport3DComplexPhaseBinding;
}

export interface Viewport3DVectorBuildReference {
  buildKey: string;
  fieldBufferId?: string | null;
  fieldRevision: string;
  groupKey: string;
  resourceKey?: string | null;
  revisionSummary: string;
  targetRevision: string;
  topologyRevision: string;
}

export interface Viewport3DFieldRenderOptions {
  analysisOverlayActive?: boolean;
  /** A validated mode/result field intent owns target field inputs before and after binary readiness. */
  analysisFieldIntentActive?: boolean;
  /** Stable owner/revision identity attached to complex surface buffers and adoption receipts. */
  analysisOverlaySourceIdentity?: {
    fieldBufferId: string;
    resourceKey: string | null;
  } | null;
  legacyResponseOverlayActive?: boolean;
  buildDomainId?: string;
  buildSessionId?: string;
  fullScalarColorMode?: string;
  fullScalarColorPalette?: string;
  fullVectorBudget?: number;
  fullVectorAnchorMode?: Viewport3DVectorAnchorMode;
  fullVectorLengthScale?: number;
  fullVectorSurfaceOffsetEnabled?: boolean;
  fullVectorSurfaceOffsetScale?: number;
  complexFieldVector?: DecodedComplexFieldVector | null;
  modeOverlay?: {
    phasorAmplitudeMax: number;
    representation: string;
  } | null;
  partFieldVectors?: ReadonlyMap<string, Viewport3DFieldVector>;
  partTargetFieldBuffers?: ReadonlyMap<string, Viewport3DTargetFieldBuffer>;
  partQuantityIds?: ReadonlyMap<string, string>;
  partScalarColorModes?: ReadonlyMap<string, string>;
  partScalarColorPalettes?: ReadonlyMap<string, string>;
  partScalarRangesByMode?: ReadonlyMap<string, ReadonlyMap<string, ScalarRange>>;
  targetRenderPlans?: ReadonlyMap<string, Viewport3DTargetRenderPlan>;
  partVectorAnchorModes?: ReadonlyMap<string, Viewport3DVectorAnchorMode>;
  partVectorBudgets?: ReadonlyMap<string, number>;
  partVectorColorModes?: ReadonlyMap<string, string>;
  partVectorScales?: ReadonlyMap<string, number>;
  partVectorScopes?: ReadonlyMap<string, "surface" | "full">;
  partVectorSurfaceOffsetEnabled?: ReadonlySet<string>;
  partVectorSurfaceOffsetScales?: ReadonlyMap<string, number>;
  scalarColorModes?: ReadonlySet<string>;
  scalarColorPalette?: string;
  scalarRangesByMode?: ReadonlyMap<string, ScalarRange>;
  scalarColorsVisible?: boolean;
  fieldRevision?: string | number | null;
  targetVisualizationRevision?: string | number | null;
  topologyRevision?: string | number | null;
  vectorColorMode?: string;
  /**
   * Static display phase. Ignored for data: complex arrays, ranges and glyph
   * anchors never depend on it, and shaders read `complexPhaseUniform` when
   * one is supplied.
   */
  visualizationPhaseRad?: number | null;
  /** Shared live phase cell bound into every complex surface and glyph. */
  complexPhaseUniform?: LivePhaseUniform | null;
  wavevectorKf?: [number, number, number];
  cellOrigin?: [number, number, number];
  floquetSpatialConvention?: string;
  phasorConvention?: string;
}

export type Viewport3DVectorAnchorMode = "center" | "tail";

interface Viewport3DVectorSegmentBuild {
  segments: Float32Array;
  nodeIndices: Uint32Array;
  /** Exact physical field sample for each emitted glyph, after filtering and decimation. */
  valueIndices?: Uint32Array;
}

export interface Viewport3DVectorSegmentOptions {
  anchorMode?: Viewport3DVectorAnchorMode;
  vectorGlyphLengthScale?: number;
  vectorGlyphScope?: "surface" | "full";
  surfaceOffsetEnabled?: boolean;
  surfaceOffsetScale?: number;
  surfaceTriangleIndices?: ArrayLike<number> | null;
}

export interface Viewport3DVectorBudgetTarget {
  id: string;
  nodeCount: number;
  visible: boolean;
}

interface Viewport3DVectorBudgetState {
  layers?: { vectors?: { density?: number | null } | null } | null;
  sampling?: { max_glyphs?: number | null } | null;
  vector_density?: number | null;
}

interface Viewport3DPositionSource {
  nodeCount: number;
  positions: ArrayLike<number>;
}

type Viewport3DVectorFieldValueResolver = (
  globalNodeIndex: number,
  selectedOffset: number,
) => number | null;

const DEFAULT_VIEWPORT_3D_VECTOR_GLYPH_BUDGET = 2048;
const RENDER_CACHE_MAX_ENTRIES_PER_OWNER = 8;
export const RENDER_CACHE_MAX_BYTES_PER_OWNER = 64 * 1024 * 1024;

interface Viewport3DRenderCacheCounter {
  byteLength: number;
  entryCount: number;
  id: string;
  label: string;
}

const renderCacheCounters = new Map<string, Viewport3DRenderCacheCounter>();

const VIEWPORT_3D_RENDER_CACHE_DEFINITIONS = [
  ["viewport3d.render.scalarColorCache", "Scalar color cache"],
  ["viewport3d.render.partScalarColorCache", "Part scalar color cache"],
  ["viewport3d.render.mappedScalarColorCache", "Mapped scalar color cache"],
  [
    "viewport3d.render.complexPhaseProjectionCache",
    "Complex phase projection cache",
  ],
  ["viewport3d.render.fullVectorSegmentCache", "Full vector segment cache"],
  ["viewport3d.render.partVectorSegmentCache", "Part vector segment cache"],
] as const;

for (const [id, label] of VIEWPORT_3D_RENDER_CACHE_DEFINITIONS) {
  renderCacheCounters.set(id, {
    byteLength: 0,
    entryCount: 0,
    id,
    label,
  });
  memoryBudgetRegistry.register(id, () => {
    const counter = renderCacheCounters.get(id);
    if (!counter) return null;
    return {
      byteLength: counter.byteLength,
      category: "render-buffer",
      entryCount: counter.entryCount,
      id,
      label: counter.label,
      maxBytes: RENDER_CACHE_MAX_BYTES_PER_OWNER,
    };
  });
}

const scalarColorCache = new WeakMap<
  Viewport3DFieldVector,
  Map<string, ScalarColorBuffer | null>
>();
const complexEnvelopeCarrierCache = new WeakMap<
  DecodedComplexFieldVector,
  Map<string, DecodedFieldVector>
>();
const partScalarColorCache = new WeakMap<
  Viewport3DTopologyPartRenderModel<Viewport3DRenderablePart>,
  WeakMap<Viewport3DFieldVector, Map<string, ScalarColorBuffer | null>>
>();
const mappedScalarColorCache = new WeakMap<
  Viewport3DTopologyRenderModel<Viewport3DRenderablePart>,
  WeakMap<Viewport3DFieldVector, Map<string, ScalarColorBuffer | null>>
>();
const fullVectorSegmentCache = new WeakMap<
  Viewport3DTopologyRenderModel<Viewport3DRenderablePart>,
  WeakMap<Viewport3DFieldVector, Map<string, Viewport3DVectorSegmentBuild | null>>
>();
const partVectorSegmentCache = new WeakMap<
  Viewport3DTopologyPartRenderModel<Viewport3DRenderablePart>,
  WeakMap<Viewport3DFieldVector, Map<string, Viewport3DVectorSegmentBuild | null>>
>();
const topologyPositionCache = new WeakMap<DecodedTopology, Float32Array>();
const topologySurfaceIndexCache = new WeakMap<DecodedTopology, Uint32Array>();
const topologySurfaceEdgeIndexCache = new WeakMap<
  DecodedTopology,
  Uint32Array | null
>();
const topologyVolumeEdgeIndexCache = new WeakMap<DecodedTopology, Uint32Array>();
const partSurfaceIndexCache = new WeakMap<
  DecodedTopology,
  WeakMap<Viewport3DSurfacePart, Uint32Array | null>
>();
const partVolumeEdgeIndexCache = new WeakMap<
  DecodedTopology,
  WeakMap<Viewport3DSurfacePart, Uint32Array | null>
>();
const surfaceEdgeIndexCache = new WeakMap<Uint32Array, Uint32Array | null>();
const surfaceNodeIndexCache = new WeakMap<Uint32Array, Uint32Array>();
const surfaceNodeNormalCache = new WeakMap<
  Viewport3DPositionSource,
  WeakMap<object, Float32Array | null>
>();

function buildTopologyPositions(topology: DecodedTopology): Float32Array {
  const cached = topologyPositionCache.get(topology);
  if (cached) return cached;

  const positions =
    topology.positions instanceof Float32Array
      ? topology.positions
      : Float32Array.from(topology.positions);
  topologyPositionCache.set(topology, positions);
  return positions;
}

function buildCachedTopologySurfaceIndices(
  topology: DecodedTopology,
): Uint32Array {
  const cached = topologySurfaceIndexCache.get(topology);
  if (cached) return cached;

  const surfaceIndices = measureViewport3DTopologyBuild(
    "fullmag.viewport3d.buildTopologySurfaceIndices",
    () => buildTopologySurfaceIndices(topology),
  );
  topologySurfaceIndexCache.set(topology, surfaceIndices);
  return surfaceIndices;
}

function buildCachedTopologyVolumeEdgeIndices(
  topology: DecodedTopology,
): Uint32Array {
  const cached = topologyVolumeEdgeIndexCache.get(topology);
  if (cached) return cached;

  const volumeEdgeIndices = measureViewport3DTopologyBuild(
    "fullmag.viewport3d.buildTopologyVolumeEdgeIndices",
    () => buildTopologyVolumeEdgeIndices(topology),
  );
  topologyVolumeEdgeIndexCache.set(topology, volumeEdgeIndices);
  return volumeEdgeIndices;
}

function buildCachedTopologySurfaceEdgeIndices(
  topology: DecodedTopology,
): Uint32Array | null {
  if (topologySurfaceEdgeIndexCache.has(topology)) {
    return topologySurfaceEdgeIndexCache.get(topology) ?? null;
  }
  const edges = measureViewport3DTopologyBuild(
    "fullmag.viewport3d.buildTopologySurfaceEdgeIndices",
    () => buildTopologySurfaceEdgeIndices(topology),
  );
  topologySurfaceEdgeIndexCache.set(topology, edges);
  return edges;
}

function getCachedPartTopologyValue<TValue>(
  cache: WeakMap<DecodedTopology, WeakMap<Viewport3DSurfacePart, TValue>>,
  topology: DecodedTopology,
  part: Viewport3DSurfacePart,
  measureName: string,
  build: () => TValue,
): TValue {
  let partCache = cache.get(topology);
  if (!partCache) {
    partCache = new WeakMap<Viewport3DSurfacePart, TValue>();
    cache.set(topology, partCache);
  }

  if (partCache.has(part)) {
    return partCache.get(part) as TValue;
  }

  const value = measureViewport3DTopologyBuild(measureName, build);
  partCache.set(part, value);
  return value;
}

function buildCachedSurfaceNodeIndices(
  surfaceIndices: Uint32Array | null,
): Uint32Array | null {
  if (!surfaceIndices) return null;
  const cached = surfaceNodeIndexCache.get(surfaceIndices);
  if (cached) return cached;

  const nodeIndices = measureViewport3DTopologyBuild(
    "fullmag.viewport3d.buildSurfaceNodeIndices",
    () => uniqueSortedIndices(surfaceIndices),
  );
  surfaceNodeIndexCache.set(surfaceIndices, nodeIndices);
  return nodeIndices;
}

function buildCachedRequiredSurfaceNodeIndices(
  surfaceIndices: Uint32Array,
): Uint32Array {
  return (
    buildCachedSurfaceNodeIndices(surfaceIndices) ??
    EMPTY_VIEWPORT_3D_TOPOLOGY_INDICES
  );
}

function measureViewport3DTopologyBuild<TValue>(
  name: string,
  build: () => TValue,
): TValue {
  const performanceTarget =
    typeof performance !== "undefined" ? performance : null;
  if (
    !performanceTarget ||
    typeof performanceTarget.mark !== "function" ||
    typeof performanceTarget.measure !== "function"
  ) {
    return build();
  }

  const startMark = `${name}:start`;
  const endMark = `${name}:end`;
  performanceTarget.mark(startMark);
  try {
    return build();
  } finally {
    performanceTarget.mark(endMark);
    try {
      performanceTarget.measure(name, startMark, endMark);
    } catch {
      // Diagnostics must never break viewport rendering.
    }
    performanceTarget.clearMarks?.(startMark);
    performanceTarget.clearMarks?.(endMark);
  }
}

function lazyValue<TValue>(build: () => TValue): () => TValue {
  let cached = false;
  let value: TValue;
  return () => {
    if (!cached) {
      value = build();
      cached = true;
    }
    return value;
  };
}

export function buildViewport3DTopologyRenderModel<
  TPart extends Viewport3DRenderablePart,
>(
  topology: DecodedTopology | null | undefined,
  magneticParts: readonly TPart[],
  airboxParts: readonly TPart[],
  magneticSurfacePartsByPartId?: ReadonlyMap<string, readonly TPart[]>,
  meshIdentity: {
    meshGenerationId?: string | null;
    meshRevision?: number | string | null;
    meshTopologyHash?: string | null;
  } = {},
  options: Viewport3DTopologyRenderModelOptions = {},
): Viewport3DTopologyRenderModel<TPart> | null {
  if (!topology) return null;

  const topologyIndexBundle = options.topologyIndexBundle ?? null;
  const topologyIndexPending = options.topologyIndexState === "pending";
  const fallbackSurfaceIndices = lazyValue(() =>
    topologyIndexBundle?.fallbackSurfaceIndices ??
    (topologyIndexPending
      ? EMPTY_VIEWPORT_3D_TOPOLOGY_INDICES
      : buildCachedTopologySurfaceIndices(topology)),
  );
  const fallbackSurfaceEdgeIndices = lazyValue(() =>
    topologyIndexBundle?.fallbackSurfaceEdgeIndices ??
    (topologyIndexPending
      ? null
      : buildCachedTopologySurfaceEdgeIndices(topology)),
  );
  const fallbackSurfaceNodeIndices = lazyValue(() =>
    topologyIndexBundle?.fallbackSurfaceNodeIndices ??
    (topologyIndexPending
      ? EMPTY_VIEWPORT_3D_TOPOLOGY_INDICES
      : buildCachedRequiredSurfaceNodeIndices(fallbackSurfaceIndices())),
  );
  const fallbackVolumeEdgeIndices = lazyValue(() =>
    topologyIndexBundle?.fallbackVolumeEdgeIndices ??
    (topologyIndexPending
      ? EMPTY_VIEWPORT_3D_TOPOLOGY_INDICES
      : buildCachedTopologyVolumeEdgeIndices(topology)),
  );
  const airboxVolumeEdgeFallback = lazyValue(() =>
    topologyIndexPending
      ? null
      : airboxParts.length > 0
      ? buildUnclaimedVolumeEdgeIndices(topology, magneticParts) ??
        fallbackVolumeEdgeIndices()
      : null,
  );

  return {
    airboxParts: airboxParts.map((part) =>
      buildViewport3DTopologyPartRenderModel(
        part,
        topology,
        airboxVolumeEdgeFallback,
        [],
        topologyIndexBundle?.airboxPartsById.get(part.id) ?? null,
        topologyIndexPending,
        magneticParts,
      ),
    ),
    get fallbackSurfaceIndices() {
      return fallbackSurfaceIndices();
    },
    get fallbackSurfaceEdgeIndices() {
      return fallbackSurfaceEdgeIndices();
    },
    get fallbackSurfaceNodeIndices() {
      return fallbackSurfaceNodeIndices();
    },
    get fallbackVolumeEdgeIndices() {
      return fallbackVolumeEdgeIndices();
    },
    magneticParts: magneticParts.map((part) =>
      buildViewport3DTopologyPartRenderModel(
        part,
        topology,
        null,
        magneticSurfacePartsByPartId?.get(part.id) ?? [],
        topologyIndexBundle?.magneticPartsById.get(part.id) ?? null,
        topologyIndexPending,
      ),
    ),
    meshGenerationId: meshIdentity.meshGenerationId ?? null,
    meshRevision: meshIdentity.meshRevision ?? null,
    meshTopologyHash: meshIdentity.meshTopologyHash ?? null,
    nodeCount: topology.nodeCount,
    positions: buildTopologyPositions(topology),
    quadraticGeometry: topology.quadraticGeometry,
    sectionCells: topology,
  };
}

function buildViewport3DTopologyPartRenderModel<
  TPart extends Viewport3DRenderablePart,
>(
  part: TPart,
  topology: DecodedTopology,
  fallbackVolumeEdgeIndices: (() => Uint32Array | null) | null = null,
  supplementalSurfaceParts: readonly TPart[] = [],
  preparedIndices: Viewport3DPreparedPartTopologyIndices | null = null,
  topologyIndexPending = false,
  excludedNodeSelections: readonly Viewport3DNodeSelection[] = [],
): Viewport3DTopologyPartRenderModel<TPart> {
  const topologyModel = buildPartTopologyModel(
    part,
    topology,
    fallbackVolumeEdgeIndices,
    supplementalSurfaceParts,
    preparedIndices,
    topologyIndexPending,
  );
  const fullNodeSelection = lazyValue(() =>
    excludedNodeSelections.length > 0
      ? buildAirOnlyVisualizationNodeSelection({
          airSelection: part,
          magneticSelections: excludedNodeSelections,
          nodeCount: topology.nodeCount,
        })
      : part,
  );
  const surfaceNodeSelection = lazyValue(() => {
    const selection = topologyModel.surfaceNodeSelection;
    if (!selection || excludedNodeSelections.length === 0) return selection;
    return buildAirOnlyVisualizationNodeSelection({
      airSelection: selection,
      magneticSelections: excludedNodeSelections,
      nodeCount: topology.nodeCount,
    });
  });
  return {
    get edgeIndices() {
      return topologyModel.edgeIndices;
    },
    get fullNodeSelection() {
      return fullNodeSelection();
    },
    part,
    get surfaceIndices() {
      return topologyModel.surfaceIndices;
    },
    get surfaceTriangleCellTypes() {
      return topologyModel.surfaceTriangleCellTypes;
    },
    get surfaceTriangleFacetIndices() {
      return topologyModel.surfaceTriangleFacetIndices;
    },
    get surfaceTriangleGlobalCellOrdinals() {
      return topologyModel.surfaceTriangleGlobalCellOrdinals;
    },
    get surfaceNodeIndices() {
      return topologyModel.surfaceNodeIndices;
    },
    get surfaceNodeSelection() {
      return surfaceNodeSelection();
    },
    get volumeEdgeIndices() {
      return topologyModel.volumeEdgeIndices;
    },
  };
}

export function buildViewport3DFieldRenderModel(
  topology:
    | Viewport3DTopologyRenderModel<Viewport3DRenderablePart>
    | null
    | undefined,
  fieldVector: Viewport3DFieldVector | null | undefined,
  scale: number,
  options: Viewport3DFieldRenderOptions = {},
): Viewport3DFieldRenderModel | null {
  if (!topology) return null;
  const complexPhaseUniform = options.complexFieldVector
    ? options.complexPhaseUniform ?? null
    : null;
  // Diagnostic only: the phase at build time. No array below depends on it.
  const visualizationPhaseRad = finitePhaseRad(
    options.visualizationPhaseRad ?? complexPhaseUniform?.value,
  );
  const modeOverlay = resolveViewport3DModeFieldOverlayRenderState(
    options.modeOverlay,
    visualizationPhaseRad,
  );
  const complexPhaseBinding: Viewport3DComplexPhaseBinding | null =
    options.complexFieldVector && visualizationPhaseRad !== null
      ? {
          cellOrigin: options.cellOrigin,
          floquetSpatialConvention: options.floquetSpatialConvention,
          phaseRad: visualizationPhaseRad,
          phasorConvention: options.phasorConvention,
          uniform: complexPhaseUniform,
          wavevectorKf: options.wavevectorKf,
        }
      : null;
  const complexCarrierFieldVector =
    complexPhaseBinding && options.complexFieldVector
      ? buildCachedComplexEnvelopeCarrier(options.complexFieldVector)
      : null;
  const scalarRangesByMode = options.scalarRangesByMode;
  const renderFieldVector =
    complexCarrierFieldVector ??
    (options.analysisFieldIntentActive ? null : fieldVector);
  const fullFieldVector = isFullTopologyFieldVector(
    renderFieldVector,
    topology,
  )
    ? renderFieldVector
    : null;
  const magneticFieldNodeIndices =
    !fullFieldVector && renderFieldVector
      ? resolveFieldVectorNodeIndices(renderFieldVector, topology)
      : null;
  const magneticFieldValueResolver = magneticFieldNodeIndices
    ? buildNodeIndexFieldValueResolver(
        magneticFieldNodeIndices,
        topology.nodeCount,
      )
    : null;

  const requestedScalarColorModes = new Set(
    options.scalarColorModes && options.scalarColorModes.size > 0
      ? [...options.scalarColorModes]
      : [],
  );
  requestedScalarColorModes.add(options.vectorColorMode ?? "magnitude");
  requestedScalarColorModes.delete("monochrome");
  const scalarColorsByMode =
    options.scalarColorsVisible === false
      ? new Map<string, ScalarColorBuffer | null>()
      : new Map(
          [...requestedScalarColorModes].map((colorMode) => [
            colorMode,
            fullFieldVector
              ? buildCachedVertexScalarColors(
                  fullFieldVector,
                  topology.nodeCount,
                  colorMode,
                  options.scalarColorPalette,
                  scalarRangesByMode?.get(colorMode),
                )
              : buildCachedMappedVertexScalarColors(
                  topology,
                  renderFieldVector,
                  magneticFieldNodeIndices,
                  colorMode,
                  options.scalarColorPalette,
                  scalarRangesByMode?.get(colorMode),
                ),
          ]),
        );
  attachComplexShaderValuesByMode(
    scalarColorsByMode,
    options.complexFieldVector,
    fullFieldVector ? null : magneticFieldNodeIndices,
    topology.nodeCount,
    complexPhaseBinding,
    scalarRangesByMode,
  );
  const scalarColors =
    scalarColorsByMode.get(options.vectorColorMode ?? "magnitude") ?? null;
  const partVectorBuilds = new Map<
    string,
    Viewport3DVectorBuildReference | null
  >();
  const partVectorSegments = new Map<string, Float32Array | null>();
  const scalarColorsByPartAndMode = new Map<
    string,
    Map<string, ScalarColorBuffer | null>
  >();
  const targetPasses = new Map<string, Viewport3DTargetRenderPassModel>();
  const hasPartBudgetPlan = Boolean(options.partVectorBudgets);
  const magneticPartSet = new Set(topology.magneticParts);
  const airboxPartSet = new Set(topology.airboxParts);

  for (const partModel of [...topology.magneticParts, ...topology.airboxParts]) {
    const partId = partModel.part.id;
    const targetRenderPlan = options.targetRenderPlans?.get(partId) ?? null;
    const targetProjectionMode = targetRenderPlan?.shader.projectionMode ?? "raw_nodal";
    const thicknessProjectionNodeMembership =
      targetProjectionMode === "thickness_average_z"
        ? buildViewport3DProjectionNodeMembership(
            partModel.fullNodeSelection,
            topology.nodeCount,
          )
        : null;
    const partBudget = targetRenderPlan
      ? targetRenderPlan.vectors.visible
        ? targetRenderPlan.vectors.budget
        : 0
      : hasPartBudgetPlan
      ? options.partVectorBudgets?.get(partId) ?? 0
      : DEFAULT_VIEWPORT_3D_VECTOR_GLYPH_BUDGET;
    const vectorScope =
      targetRenderPlan?.vectors.scope ?? options.partVectorScopes?.get(partId) ?? "full";
    const vectorSelection =
      vectorScope === "surface"
        ? partModel.surfaceNodeSelection ?? EMPTY_VIEWPORT_3D_NODE_SELECTION
        : partModel.fullNodeSelection;
    const partScale =
      targetRenderPlan?.vectors.lengthScale ??
      options.partVectorScales?.get(partId) ??
      1;
    const surfaceOffsetEnabled =
      targetRenderPlan?.vectors.surfaceOffsetEnabled ??
      options.partVectorSurfaceOffsetEnabled?.has(partId) ??
      false;
    const surfaceOffsetScale =
      targetRenderPlan?.vectors.surfaceOffsetScale ??
      options.partVectorSurfaceOffsetScales?.get(partId) ??
      0;
    const resolvedPartFieldInput = resolveViewport3DTargetFieldInput({
      fallbackFieldVector: fullFieldVector,
      legacyPartFieldVectors: options.partFieldVectors,
      partId,
      targetFieldBuffers: options.partTargetFieldBuffers,
    });
    // An active analysis-field intent owns the surface/vector source for its lifetime,
    // including the metadata/binary handoff. Scoped live buffers are retained
    // in their resource maps but cannot replace the active mode field.
    const explicitPartFieldBuffer = options.analysisFieldIntentActive
      ? null
      : resolvedPartFieldInput.explicitFieldBuffer;
    const explicitPartFieldVector = options.analysisFieldIntentActive
      ? null
      : resolvedPartFieldInput.explicitFieldVector;
    const resolvedPartFieldVector = options.analysisFieldIntentActive
      ? fullFieldVector
      : resolvedPartFieldInput.fieldVector;
    const partUsesMagneticOnlyField = Boolean(
      !explicitPartFieldVector &&
        !resolvedPartFieldVector &&
        !fullFieldVector &&
        magneticFieldValueResolver &&
        magneticPartSet.has(partModel),
    );
    const partFieldVector =
      resolvedPartFieldVector ??
      (partUsesMagneticOnlyField ? renderFieldVector : null);
    const partFieldMatchesTopology = fieldVectorMatchesTopology(
      partFieldVector,
      topology,
    );
    const isScopedPartFieldVector = Boolean(
      partFieldVector &&
        partFieldVector !== renderFieldVector &&
        partFieldVector.pointCount < topology.nodeCount,
    );
    const partFieldNodeIndices =
      partFieldVector && partFieldVector !== renderFieldVector
        ? resolveFieldVectorNodeIndices(partFieldVector, topology)
        : null;
    const scopedPartFieldNodeIndices =
      isScopedPartFieldVector ? partFieldNodeIndices : null;
    const partProjectionFieldNodeIndices =
      partFieldVector && partFieldVector !== renderFieldVector
        ? partFieldNodeIndices ??
          resolveLegacyPartFieldNodeIndices(
            partFieldVector,
            partModel,
            topology,
          )
        : null;
    const scopedPartFieldNodeSelection = scopedPartFieldNodeIndices
      ? nodeIndicesToSelection(scopedPartFieldNodeIndices)
      : null;
    const scopedVectorSelection =
      isScopedPartFieldVector && partFieldVector
        ? {
            renderSelection: scopedPartFieldNodeSelection
              ? airboxPartSet.has(partModel)
                ? intersectNodeSelections(
                    scopedPartFieldNodeSelection,
                    vectorSelection,
                    topology,
                  )
                : scopedPartFieldNodeSelection
              : { nodeCount: 0, nodeStart: 0 },
          }
        : { renderSelection: vectorSelection };
    const renderVectorSelection = partUsesMagneticOnlyField && magneticFieldNodeIndices
      ? intersectNodeSelections(
          nodeIndicesToSelection(magneticFieldNodeIndices),
          scopedVectorSelection.renderSelection,
          topology,
        )
      : scopedVectorSelection.renderSelection;
    const scopedFieldExceedsCarrier = Boolean(
      airboxPartSet.has(partModel) &&
        partFieldVector &&
        partFieldVector.pointCount >
          resolveNodeSelectionCount(vectorSelection, topology),
    );
    const partScalarColorMode = targetRenderPlan
      ? targetRenderPlan.colorbar.scalarColorMode
      : options.partScalarColorModes?.get(partId);
    const partSurfaceScalarColorMode = targetRenderPlan
      ? targetRenderPlan.shader.visible
        ? targetRenderPlan.shader.scalarColorMode
        : null
      : partScalarColorMode;
    const partQuantityId =
      targetRenderPlan?.quantityId ?? options.partQuantityIds?.get(partId);
    const partScalarColorPalette =
      targetRenderPlan?.shader.palette ??
      options.partScalarColorPalettes?.get(partId) ??
      options.scalarColorPalette;
    const partScalarColorModes =
      targetRenderPlan
        ? new Set(
            [partSurfaceScalarColorMode, partScalarColorMode].filter(
              (mode): mode is string => mode != null,
            ),
          )
        : partScalarColorMode === undefined
        ? partFieldVector && partFieldVector !== renderFieldVector
          ? requestedScalarColorModes
          : null
        : new Set([partScalarColorMode]);
    let partScalarColorsByMode: Map<string, ScalarColorBuffer | null> | null =
      null;
    if (
      options.scalarColorsVisible !== false &&
      partFieldVector &&
      partScalarColorModes &&
      partScalarColorModes.size > 0
    ) {
      const partScalarRangesByMode = options.analysisFieldIntentActive
        ? scalarRangesByMode
        : options.partScalarRangesByMode?.get(partId) ??
          (partFieldVector === renderFieldVector ? scalarRangesByMode : null);
      partScalarColorsByMode = new Map<string, ScalarColorBuffer | null>();
      for (const colorMode of partScalarColorModes) {
        if (!colorMode) continue;
        const manualScalarRange = options.analysisFieldIntentActive
          ? null
          : resolveViewport3DTargetScalarRange({
              colorMode,
              fallbackRange: null,
              fieldQuantityId: partQuantityId ?? partFieldVector.quantityId,
              targetPlan: targetRenderPlan,
            });
        const scalarRange = manualScalarRange ?? resolveViewport3DTargetScalarRange({
          colorMode,
          fallbackRange: partScalarRangesByMode?.get(colorMode),
          fieldQuantityId: partQuantityId ?? partFieldVector.quantityId,
          targetPlan: options.analysisFieldIntentActive
            ? null
            : targetRenderPlan,
        });
        const builtScalarColors =
          !partFieldMatchesTopology
            ? null
            : explicitPartFieldBuffer &&
              !viewport3DTargetFieldBufferCanServeSurface(
                explicitPartFieldBuffer,
                colorMode,
                partQuantityId,
              targetProjectionMode ?? "raw_nodal",
              )
            ? null
            : targetProjectionMode === "surface_faces"
            ? buildCachedSurfaceFaceScalarColors(
                partModel,
                topology,
                partFieldVector,
                colorMode,
                partScalarColorPalette,
                scalarRange,
                partProjectionFieldNodeIndices,
              )
            : targetProjectionMode === "thickness_average_z"
            ? buildCachedThicknessAverageZScalarColors(
                partModel,
                topology,
                partFieldVector,
                colorMode,
                partScalarColorPalette,
                scalarRange,
                partProjectionFieldNodeIndices,
                thicknessProjectionNodeMembership,
              )
            : buildCachedPartVertexScalarColors(
                partModel,
                topology,
                partFieldVector,
                partFieldNodeIndices,
                colorMode,
                partScalarColorPalette,
                scalarRange,
              );
        const scalarColorsWithIdentity = attachScalarColorSourceIdentity(
          builtScalarColors,
          options.analysisFieldIntentActive &&
              options.analysisOverlaySourceIdentity
            ? options.analysisOverlaySourceIdentity
            : resolveFieldBufferSourceIdentity(
                explicitPartFieldBuffer,
                partFieldVector,
              ),
        );
        const scalarColorRangeSource: NonNullable<ScalarColorBuffer["rangeSource"]> =
          manualScalarRange
            ? "manual"
            : targetProjectionMode === "surface_faces"
              ? "face_values"
              : targetProjectionMode === "thickness_average_z"
                ? "projected_values"
                : "raw_nodal";
        const scalarColorsWithRangeSource = scalarColorsWithIdentity
          ? {
              ...scalarColorsWithIdentity,
              rangeSource: scalarColorRangeSource,
            }
          : null;
        if (
          options.analysisFieldIntentActive &&
          options.complexFieldVector &&
          complexPhaseBinding &&
          scalarColorsWithRangeSource
        ) {
          const complexNodeIndices = fullFieldVector
            ? null
            : renderFieldVector
              ? resolveFieldVectorNodeIndices(renderFieldVector, topology)
              : null;
          const projectionMode = scalarColorsWithRangeSource.projectionMode;
          const explicitRange = scalarRange;
          if (
            projectionMode === "surface_faces" ||
            projectionMode === "thickness_average_z"
          ) {
            // Depends on the target membership, so it is rebuilt with the
            // render model; it never depends on the display phase.
            const projectedComplexValues =
              buildProjectedComplexSurfaceShaderValues({
                complexFieldVector: options.complexFieldVector,
                positions: topology.positions,
                projectionNodeMembership:
                  projectionMode === "thickness_average_z"
                    ? thicknessProjectionNodeMembership
                    : null,
                projectionMode,
                surfaceIndices: partModel.surfaceIndices,
                targetNodeIndices: complexNodeIndices,
                vertexCount: topology.nodeCount,
              });
            if (
              projectedComplexValues &&
              projectedComplexValues.complexRealValues.length ===
                scalarColorsWithRangeSource.colors.length &&
              projectedComplexValues.complexImagValues.length ===
                scalarColorsWithRangeSource.colors.length
            ) {
              scalarColorsWithRangeSource.complexRealValues =
                projectedComplexValues.complexRealValues;
              scalarColorsWithRangeSource.complexImagValues =
                projectedComplexValues.complexImagValues;
              applyComplexPhaseBinding(
                scalarColorsWithRangeSource,
                complexPhaseBinding,
                colorMode,
                explicitRange,
              );
            }
          } else {
            attachComplexShaderValues(
              scalarColorsWithRangeSource,
              options.complexFieldVector,
              complexNodeIndices,
              topology.nodeCount,
              complexPhaseBinding,
              colorMode,
              explicitRange,
            );
          }
        }
        partScalarColorsByMode.set(colorMode, scalarColorsWithRangeSource);
      }
      scalarColorsByPartAndMode.set(partId, partScalarColorsByMode);
    }
    // Only build a scoped resolver when the part field data is genuinely scoped (fewer points
    // than the full topology). When the API returns full-domain data for a scoped request
    // (e.g. scope_kind=airbox returning all 18701 nodes), applying the resolver would read
    // field values at the wrong (local) indices instead of the correct global node indices.
    const fieldValueResolver =
      partFieldVector &&
      (partUsesMagneticOnlyField
        ? magneticFieldValueResolver
        : partFieldNodeIndices
          ? buildNodeIndexFieldValueResolver(
              partFieldNodeIndices,
              topology.nodeCount,
            )
          : null);
    const anchorMode =
      targetRenderPlan?.vectors.anchorMode ??
      options.partVectorAnchorModes?.get(partId) ??
      "center";
    const partSegmentBuild =
      scopedFieldExceedsCarrier || !partFieldMatchesTopology
        ? null
        : isScopedPartFieldVector && !scopedPartFieldNodeIndices
        ? null
        : explicitPartFieldBuffer &&
      !viewport3DTargetFieldBufferCanServeVectors(
        explicitPartFieldBuffer,
        partQuantityId,
      )
        ? null
        : buildCachedPartVectorSegments(
            partModel,
            topology,
            partFieldVector,
            renderVectorSelection,
            vectorScope,
            scale * partScale,
            partBudget,
            {
              anchorMode,
              vectorGlyphLengthScale: partScale,
              vectorGlyphScope: vectorScope,
              surfaceOffsetEnabled,
              surfaceOffsetScale,
              surfaceTriangleIndices:
                surfaceOffsetEnabled ? partModel.surfaceIndices : null,
            },
            fieldValueResolver,
          );
    const partSegments = partSegmentBuild?.segments ?? null;
    const glyphColorMode = targetRenderPlan?.vectors.colorMode ??
      options.partVectorColorModes?.get(partId) ?? options.vectorColorMode ?? "orientation";
    const physicalGlyphColors = partSegmentBuild && partFieldVector
      ? buildViewport3DPhysicalGlyphColors({
          field: partFieldVector,
          sampleIndices: partSegmentBuild.valueIndices ?? partSegmentBuild.nodeIndices,
          colorMode: glyphColorMode,
          palette: partScalarColorPalette ?? "viridis",
          range: partScalarColorsByMode?.get(glyphColorMode)?.range ??
            options.partScalarRangesByMode?.get(partId)?.get(glyphColorMode),
        })
      : null;
    partVectorSegments.set(partId, partSegments);
    const partVectorBuildReference = buildVectorGlyphBuildReference({
      budget: partBudget,
      fieldVector: partFieldVector,
      fieldBuffer: explicitPartFieldBuffer,
      options,
      scale: scale * partScale,
      scopeId: partId,
      scopeKind: vectorScope,
      segments: partSegments,
      topology,
      vectorAnchorMode: anchorMode,
      vectorSurfaceOffsetEnabled: surfaceOffsetEnabled,
      vectorSurfaceOffsetScale: surfaceOffsetScale,
    });
    partVectorBuilds.set(partId, partVectorBuildReference);
    const partComplexGlyphData =
      complexPhaseBinding &&
      options.complexFieldVector &&
      partSegmentBuild &&
      partFieldVector === renderFieldVector
        ? buildComplexVectorGlyphsFromSegments({
            anchorMode,
            buildKey:
              partVectorBuildReference?.buildKey ?? `${partId}:complex-glyphs`,
            complexField: options.complexFieldVector,
            nodeIndices: partSegmentBuild.nodeIndices,
            positions: topology.positions,
            sampleIndices:
              partSegmentBuild.valueIndices ?? partSegmentBuild.nodeIndices,
            segments: partSegmentBuild.segments,
          })
        : null;
    const partComplexGlyphs: Viewport3DComplexGlyphPass | null =
      partComplexGlyphData && complexPhaseBinding
        ? {
            colorMode: glyphColorMode,
            colorRange:
              (options.analysisFieldIntentActive
                ? scalarRangesByMode
                : options.partScalarRangesByMode?.get(partId) ?? scalarRangesByMode
              )?.get(glyphColorMode) ??
              partScalarColorsByMode?.get(glyphColorMode)?.range ??
              complexVectorGlyphColorRange(partComplexGlyphData, glyphColorMode),
            glyphs: partComplexGlyphData,
            palette: partScalarColorPalette ?? null,
            phase: complexPhaseBinding,
          }
        : null;
    const activePartScalarColors =
      partSurfaceScalarColorMode == null
        ? null
        : partScalarColorsByMode?.get(partSurfaceScalarColorMode) ?? null;
    targetPasses.set(partId, {
      fieldBuffer: explicitPartFieldBuffer
        ? targetFieldBufferSource(explicitPartFieldBuffer)
        : null,
      fieldBufferState: resolveViewport3DTargetFieldBufferState({
        explicitPartFieldBuffer,
        explicitPartFieldVector,
        partFieldVector: partFieldVector ?? null,
      }),
      surface: {
        degradation: resolveViewport3DTargetSurfaceDegradation({
          colorMode: partSurfaceScalarColorMode ?? null,
          explicitPartFieldBuffer,
          quantityId: partQuantityId,
          projectionMode: targetProjectionMode,
          scalarColors: activePartScalarColors,
        }),
        passId: `${partId}:surface`,
        projectionMode: targetProjectionMode,
        scalarColorMode: partSurfaceScalarColorMode ?? null,
        scalarColors: activePartScalarColors,
      },
      vectors: {
        buildReference: partVectorBuildReference,
        degradation: resolveViewport3DTargetVectorDegradation({
          explicitPartFieldBuffer,
          partBudget,
          quantityId: partQuantityId,
          segments: partSegments,
        }),
        passId: `${partId}:vector-glyph`,
        segments: partSegments,
        nodeIndices: partSegmentBuild?.nodeIndices ?? null,
        glyphColors: physicalGlyphColors?.colors ?? null,
        colorScale: visibleComplexGlyphScale(partComplexGlyphs, partFieldVector?.quantityId) ??
          physicalGlyphColors?.scale ?? null,
        complexGlyphs: partComplexGlyphs,
      },
    });
  }

  const fullVectorBudget =
    options.fullVectorBudget ?? DEFAULT_VIEWPORT_3D_VECTOR_GLYPH_BUDGET;
  const fullVectorAnchorMode = options.fullVectorAnchorMode ?? "center";
  const fullVectorLengthScale = options.fullVectorLengthScale ?? 1;
  const fullVectorSurfaceOffsetEnabled =
    options.fullVectorSurfaceOffsetEnabled ?? false;
  const fullVectorSurfaceOffsetScale =
    options.fullVectorSurfaceOffsetScale ?? 0;
  const fullSegmentBuild = buildCachedFullVectorSegments(
    topology,
    fullFieldVector,
    scale,
    fullVectorBudget,
    {
      anchorMode: fullVectorAnchorMode,
      vectorGlyphLengthScale: fullVectorLengthScale,
      vectorGlyphScope: "full",
      surfaceOffsetEnabled: fullVectorSurfaceOffsetEnabled,
      surfaceOffsetScale: fullVectorSurfaceOffsetScale,
      surfaceTriangleIndices:
        fullVectorSurfaceOffsetEnabled === true
          ? topology.fallbackSurfaceIndices
          : null,
    },
  );
  const fullVectorSegments = fullSegmentBuild?.segments ?? null;
  const fullVectorBuild = buildVectorGlyphBuildReference({
    budget: fullVectorBudget,
    fieldVector: fullFieldVector,
    options,
    scale: scale * fullVectorLengthScale,
    scopeId: "full",
    scopeKind: "full",
    segments: fullVectorSegments,
    topology,
    vectorAnchorMode: fullVectorAnchorMode,
    vectorSurfaceOffsetEnabled: fullVectorSurfaceOffsetEnabled,
    vectorSurfaceOffsetScale: fullVectorSurfaceOffsetScale,
  });
  const fullScalarColorMode = options.fullScalarColorMode ?? null;
  const fullScalarColorPalette =
    options.fullScalarColorPalette ?? options.scalarColorPalette;
  const fullTargetVectorsRequested = (options.fullVectorBudget ?? 0) > 0;
  const fullScalarColors =
    options.scalarColorsVisible === false || !fullScalarColorMode
      ? null
      : fullScalarColorPalette === options.scalarColorPalette
        ? scalarColorsByMode.get(fullScalarColorMode) ?? null
        : fullFieldVector
          ? buildCachedVertexScalarColors(
              fullFieldVector,
              topology.nodeCount,
              fullScalarColorMode,
              fullScalarColorPalette,
              scalarRangesByMode?.get(fullScalarColorMode),
            )
          : buildCachedMappedVertexScalarColors(
              topology,
              renderFieldVector,
              magneticFieldNodeIndices,
              fullScalarColorMode,
              fullScalarColorPalette,
              scalarRangesByMode?.get(fullScalarColorMode),
            );
  const resolveFullComplexGlyphPass = (): Viewport3DComplexGlyphPass | null => {
    if (
      !fullTargetVectorsRequested ||
      !complexPhaseBinding ||
      !options.complexFieldVector ||
      !fullSegmentBuild
    ) {
      return null;
    }
    const glyphs = buildComplexVectorGlyphsFromSegments({
      anchorMode: fullVectorAnchorMode,
      buildKey: fullVectorBuild?.buildKey ?? "full:complex-glyphs",
      complexField: options.complexFieldVector,
      nodeIndices: fullSegmentBuild.nodeIndices,
      positions: topology.positions,
      sampleIndices: fullSegmentBuild.valueIndices ?? fullSegmentBuild.nodeIndices,
      segments: fullSegmentBuild.segments,
    });
    const colorMode = options.vectorColorMode ?? "orientation";
    return glyphs
      ? {
          colorMode,
          colorRange: scalarRangesByMode?.get(colorMode) ??
            (fullScalarColors?.colorMode === colorMode ? fullScalarColors.range : null) ??
            complexVectorGlyphColorRange(glyphs, colorMode),
          glyphs,
          palette: fullScalarColorPalette ?? null,
          phase: complexPhaseBinding,
        }
      : null;
  };
  if (fullScalarColorMode || fullTargetVectorsRequested) {
    const fullComplexGlyphs = resolveFullComplexGlyphPass();
    targetPasses.set(FULL_VIEWPORT_3D_TARGET_ID, {
      fieldBuffer: null,
      fieldBufferState: fullFieldVector ? "derived-global" : "missing",
      surface: {
        degradation: resolveViewport3DTargetSurfaceDegradation({
          colorMode: fullScalarColorMode,
          explicitPartFieldBuffer: null,
          projectionMode: "raw_nodal",
          scalarColors: fullScalarColors,
        }),
        passId: `${FULL_VIEWPORT_3D_TARGET_ID}:surface`,
        projectionMode: "raw_nodal",
        scalarColorMode: fullScalarColorMode,
        scalarColors: fullScalarColors,
      },
      vectors: {
        buildReference: fullTargetVectorsRequested ? fullVectorBuild : null,
        degradation: resolveViewport3DTargetVectorDegradation({
          explicitPartFieldBuffer: null,
          partBudget: fullTargetVectorsRequested ? fullVectorBudget : 0,
          segments: fullTargetVectorsRequested ? fullVectorSegments : null,
        }),
        passId: `${FULL_VIEWPORT_3D_TARGET_ID}:vector-glyph`,
        segments: fullTargetVectorsRequested ? fullVectorSegments : null,
        nodeIndices: fullTargetVectorsRequested ? fullSegmentBuild?.nodeIndices ?? null : null,
        complexGlyphs: fullComplexGlyphs,
        colorScale: visibleComplexGlyphScale(fullComplexGlyphs, renderFieldVector?.quantityId),
      },
    });
  }
  const derivedWorkItems = planViewport3DDerivedWorkItems({
    complexFieldVector: complexPhaseBinding ? options.complexFieldVector : null,
    targetPasses,
  });
  const targetDiagnostics = summarizeViewport3DTargetDiagnostics({
    derivedWorkItems,
    targetPasses,
  });

  return {
    quantityData: renderFieldVector && (fullFieldVector || magneticFieldNodeIndices) ? {
      quantityId: renderFieldVector.quantityId,
      pointCount: renderFieldVector.pointCount,
      valueCount: renderFieldVector.values.length,
    } : null,
    analysisOverlayActive: Boolean(options.analysisOverlayActive),
    legacyResponseOverlayActive: Boolean(options.legacyResponseOverlayActive),
    complexFieldVector: options.complexFieldVector ?? null,
    derivedWorkItems,
    fullVectorBuild,
    fullVectorSegments,
    modeOverlay,
    partVectorBuilds,
    partVectorSegments,
    scalarColors,
    scalarColorsByPartAndMode,
    scalarColorsByMode,
    targetDiagnostics,
    targetPasses,
    visualizationPhaseRad,
  };
}

function visibleComplexGlyphScale(
  pass: Viewport3DComplexGlyphPass | null,
  quantityId: string | undefined,
): Viewport3DVisibleColorScale | null {
  if (!pass?.colorRange || !quantityId || !["magnitude", "x", "y", "z"].includes(pass.colorMode)) {
    return null;
  }
  return {
    colorMode: pass.colorMode,
    colorPalette: pass.palette ?? "viridis",
    quantityId,
    range: pass.colorRange,
  };
}

function resolveViewport3DModeFieldOverlayRenderState(
  modeOverlay: Viewport3DFieldRenderOptions["modeOverlay"],
  phaseRad: number | null,
): Viewport3DModeFieldOverlayRenderState | null {
  if (
    !modeOverlay ||
    phaseRad === null ||
    !Number.isFinite(modeOverlay.phasorAmplitudeMax) ||
    modeOverlay.phasorAmplitudeMax < 0 ||
    modeOverlay.representation.length === 0
  ) {
    return null;
  }
  return {
    phasorAmplitudeMax: modeOverlay.phasorAmplitudeMax,
    phasorPhaseRad: phaseRad,
    representation: modeOverlay.representation,
  };
}

function resolveViewport3DTargetFieldBufferState({
  explicitPartFieldBuffer,
  explicitPartFieldVector,
  partFieldVector,
}: {
  explicitPartFieldBuffer: Viewport3DTargetFieldBuffer | null;
  explicitPartFieldVector: Viewport3DFieldVector | null;
  partFieldVector: Viewport3DFieldVector | null;
}): Viewport3DTargetFieldBufferState {
  if (explicitPartFieldBuffer) return "target-buffer";
  if (explicitPartFieldVector) return "legacy-implicit";
  if (partFieldVector) return "derived-global";
  return "missing";
}

function targetFieldBufferSource(
  buffer: Viewport3DTargetFieldBuffer,
): Viewport3DTargetFieldBufferSource {
  return {
    bufferId: buffer.bufferId,
    cacheResourceKey: buffer.cacheResourceKey ?? null,
    capability: buffer.capability,
    component: buffer.component,
    componentCount: buffer.componentCount,
    consumers: buffer.consumers,
    currentDomainGenerationId: buffer.currentDomainGenerationId,
    currentMeshTopologyHash: buffer.currentMeshTopologyHash,
    decodedFieldVector:
      buffer.capability === "synthetic-full-vector" ? null : buffer.fieldVector,
    fieldRevision: buffer.fieldRevision,
    indexing: buffer.indexing,
    meshTopologyHash: buffer.meshTopologyHash,
    domainGenerationId: buffer.domainGenerationId,
    nodeIndexCount: buffer.nodeIndices?.length ?? null,
    nodeIndices: buffer.nodeIndices,
    pointCount: buffer.pointCount,
    quantityId: buffer.quantityId,
    requestId: buffer.requestId,
    resourceKey: buffer.resourceKey,
    sampled: buffer.sampled,
    scopeId: buffer.scopeId,
    scopeKind: buffer.scopeKind,
    topologyRevision: buffer.topologyRevision,
    values: buffer.values,
    vectorComponentCount: buffer.vectorComponentCount,
  };
}

function resolveViewport3DTargetSurfaceDegradation({
  colorMode,
  explicitPartFieldBuffer,
  projectionMode,
  quantityId,
  scalarColors,
}: {
  colorMode: string | null;
  explicitPartFieldBuffer: Viewport3DTargetFieldBuffer | null;
  projectionMode: SurfaceFieldProjectionMode;
  quantityId?: string | null;
  scalarColors: ScalarColorBuffer | null;
}): Viewport3DTargetPassDegradation | null {
  if (!colorMode) return null;
  if (
    explicitPartFieldBuffer &&
    !viewport3DTargetFieldBufferMatchesQuantity(
      explicitPartFieldBuffer,
      quantityId,
    )
  ) {
    return "buffer-quantity-mismatch";
  }
  if (
    explicitPartFieldBuffer &&
    !viewport3DTargetFieldBufferCanServeSurface(
      explicitPartFieldBuffer,
      colorMode,
      quantityId,
      projectionMode,
    )
  ) {
    return explicitPartFieldBuffer.sampled
      ? "sampled-buffer-not-surface-capable"
      : "buffer-not-surface-capable";
  }
  return scalarColors ? null : "surface-colors-unavailable";
}

function resolveViewport3DTargetVectorDegradation({
  explicitPartFieldBuffer,
  partBudget,
  quantityId,
  segments,
}: {
  explicitPartFieldBuffer: Viewport3DTargetFieldBuffer | null;
  partBudget: number;
  quantityId?: string | null;
  segments: Float32Array | null;
}): Viewport3DTargetPassDegradation | null {
  if (partBudget <= 0) return null;
  if (
    explicitPartFieldBuffer &&
    !viewport3DTargetFieldBufferMatchesQuantity(
      explicitPartFieldBuffer,
      quantityId,
    )
  ) {
    return "buffer-quantity-mismatch";
  }
  if (
    explicitPartFieldBuffer &&
    !viewport3DTargetFieldBufferCanServeVectors(
      explicitPartFieldBuffer,
      quantityId,
    )
  ) {
    return explicitPartFieldBuffer.capability === "scalar-complete"
      ? "scalar-buffer-not-vector-capable"
      : "buffer-not-vector-capable";
  }
  return segments ? null : "vector-segments-unavailable";
}

function buildVectorGlyphBuildReference({
  budget,
  fieldVector,
  fieldBuffer,
  options,
  scale,
  scopeId,
  scopeKind,
  segments,
  topology,
  vectorAnchorMode,
  vectorSurfaceOffsetEnabled,
  vectorSurfaceOffsetScale,
}: {
  budget: number;
  fieldVector: Viewport3DFieldVector | null | undefined;
  fieldBuffer?: Viewport3DTargetFieldBuffer | null;
  options: Viewport3DFieldRenderOptions;
  scale: number;
  scopeId: string;
  scopeKind: string;
  segments: Float32Array | null;
  topology: Viewport3DTopologyRenderModel<Viewport3DRenderablePart>;
  vectorAnchorMode: Viewport3DVectorAnchorMode;
  vectorSurfaceOffsetEnabled: boolean;
  vectorSurfaceOffsetScale: number;
}): Viewport3DVectorBuildReference | null {
  if (!segments || !fieldVector) return null;
  const topologyRevision = revisionToString(
    options.topologyRevision ?? topology.meshRevision,
  );
  const fieldRevision = revisionToString(
    fieldBuffer ? fieldBuffer.fieldRevision : options.fieldRevision,
  );
  if (!topologyRevision || !fieldRevision) return null;

  const sessionId = options.buildSessionId ?? "current";
  const domainId =
    options.buildDomainId ?? topology.meshGenerationId ?? "viewport-3d";
  const quantityId = fieldVector.quantityId;
  const samplingRevision = [
    options.vectorColorMode ?? "magnitude",
    scopeKind,
    scopeId,
    budget,
    scale,
    vectorAnchorMode,
    vectorSurfaceOffsetEnabled,
    vectorSurfaceOffsetScale,
  ].join(":");
  const styleRevision = "vector-segments-v1";
  const targetVisualizationRevision =
    revisionToString(options.targetVisualizationRevision) ?? "unknown";
  const buildKey = buildViewport3DVectorGlyphJobKey({
    algorithmVersion: 1,
    component: "full",
    domainId,
    domainGenerationId: fieldVector.domainGenerationId ?? topology.meshGenerationId,
    fieldRevision,
    quantityId,
    samplingRevision,
    scopeId,
    scopeKind,
    sessionId,
    styleRevision,
    targetVisualizationRevision,
    topologyRevision,
  });
  const sourceIdentity =
    options.analysisFieldIntentActive && options.analysisOverlaySourceIdentity
      ? options.analysisOverlaySourceIdentity
      : resolveFieldBufferSourceIdentity(fieldBuffer ?? null, fieldVector);
  const groupKey = [
    "vector-glyph",
    sessionId,
    domainId,
    quantityId,
    scopeKind,
    scopeId,
  ].join(":");
  const revisionSummary = [
    `topology=${topologyRevision}`,
    `field=${fieldRevision}`,
    `quantity=${quantityId}`,
    `scope=${scopeKind}:${scopeId}`,
  ].join(" ");

  return {
    buildKey,
    ...sourceIdentity,
    fieldRevision,
    groupKey,
    revisionSummary,
    targetRevision: `field=${fieldRevision}`,
    topologyRevision,
  };
}

function attachScalarColorSourceIdentity(
  scalarColors: ScalarColorBuffer | null,
  identity: { fieldBufferId: string | null; resourceKey: string | null },
): ScalarColorBuffer | null {
  if (!scalarColors) return null;
  if (
    scalarColors.sourceFieldBufferId !== undefined ||
    scalarColors.sourceResourceKey !== undefined
  ) {
    return scalarColors;
  }
  return {
    ...scalarColors,
    sourceFieldBufferId: identity.fieldBufferId,
    sourceResourceKey: identity.resourceKey,
  };
}

function resolveFieldBufferSourceIdentity(
  fieldBuffer: Viewport3DTargetFieldBuffer | null,
  fieldVector: Viewport3DFieldVector | null | undefined,
): { fieldBufferId: string | null; resourceKey: string | null } {
  if (fieldBuffer) {
    return {
      fieldBufferId: fieldBuffer.bufferId,
      resourceKey: fieldBuffer.resourceKey,
    };
  }
  return {
    fieldBufferId: fieldVector
      ? `decoded:${fieldVector.quantityId}:${fieldVector.pointCount}:${fieldVector.values.byteLength}`
      : null,
    resourceKey: null,
  };
}

function revisionToString(
  revision: string | number | null | undefined,
): string | null {
  if (typeof revision === "number" && Number.isFinite(revision)) {
    return String(revision);
  }
  if (typeof revision === "string" && revision.length > 0) {
    return revision;
  }
  return null;
}

function finitePhaseRad(value: number | null | undefined): number | null {
  return typeof value === "number" && Number.isFinite(value) ? value : null;
}

export interface Viewport3DComplexPhaseBinding {
  cellOrigin?: [number, number, number];
  floquetSpatialConvention?: string;
  /** Phase at build time, kept for diagnostics and static consumers. */
  phaseRad: number;
  phasorConvention?: string;
  /** Shared live cell; when set, shaders read the phase from it. */
  uniform: LivePhaseUniform | null;
  wavevectorKf?: [number, number, number];
}

/**
 * Phase-independent real carrier for a complex field: per component the
 * cycle envelope sqrt(Re^2 + Im^2). It drives sampling, node mapping and the
 * CPU fallback colors; the visible complex values are projected on the GPU.
 * A node is zero here only when its complex amplitude is zero, so glyph
 * selection does not change with the display phase.
 */
function buildCachedComplexEnvelopeCarrier(
  complexFieldVector: DecodedComplexFieldVector,
): DecodedFieldVector {
  return getCachedValue(
    complexEnvelopeCarrierCache,
    complexFieldVector,
    `envelope:${complexFieldVector.componentCount}`,
    () => buildComplexEnvelopeCarrier(complexFieldVector),
    "viewport3d.render.complexEnvelopeCarrierCache",
  );
}

function buildComplexEnvelopeCarrier(
  complexFieldVector: DecodedComplexFieldVector,
): DecodedFieldVector {
  const componentCount = complexFieldVector.componentCount;
  const envelopeValues = new Float64Array(
    complexFieldVector.pointCount * componentCount,
  );
  for (let target = 0; target < envelopeValues.length; target += 1) {
    const real = complexFieldVector.values[target * 2] ?? 0;
    const imag = complexFieldVector.values[target * 2 + 1] ?? 0;
    envelopeValues[target] = Math.hypot(real, imag);
  }

  return {
    dtype: "float64",
    domainGenerationId: complexFieldVector.domainGenerationId,
    formatVersion: complexFieldVector.formatVersion,
    grid: complexFieldVector.grid,
    indexing: complexFieldVector.indexing,
    meshTopologyHash: complexFieldVector.meshTopologyHash,
    meshTopologyRevision: complexFieldVector.meshTopologyRevision,
    nComp: componentCount,
    nodeIndices: complexFieldVector.nodeIndices,
    pointCount: complexFieldVector.pointCount,
    quantityId: complexFieldVector.quantityId,
    scopeId: complexFieldVector.scopeId,
    scopeKind: complexFieldVector.scopeKind,
    valueCount: envelopeValues.length,
    values: envelopeValues,
  };
}

const complexEnvelopeRangeCache = new WeakMap<
  Float32Array,
  Map<string, ScalarRange>
>();

/**
 * Color range that holds for the whole oscillation cycle of the per-vertex
 * complex values: magnitude [0, max sqrt(|Re|^2 + |Im|^2)] and, per
 * component c, +/- max hypot(Re_c, Im_c). Cached per attribute array.
 */
export function complexEnvelopeScalarRange(
  complexRealValues: Float32Array,
  complexImagValues: Float32Array,
  colorMode: string,
): ScalarRange | null {
  const componentIndex =
    colorMode === "x" ? 0 : colorMode === "y" ? 1 : colorMode === "z" ? 2 : null;
  if (componentIndex === null && colorMode !== "magnitude") return null;
  let byMode = complexEnvelopeRangeCache.get(complexRealValues);
  if (!byMode) {
    byMode = new Map();
    complexEnvelopeRangeCache.set(complexRealValues, byMode);
  }
  const cached = byMode.get(colorMode);
  if (cached) return cached;
  let maximum = 0;
  const vertexCount = Math.floor(
    Math.min(complexRealValues.length, complexImagValues.length) / 3,
  );
  for (let vertex = 0; vertex < vertexCount; vertex += 1) {
    const offset = vertex * 3;
    let value = 0;
    if (componentIndex === null) {
      for (let component = 0; component < 3; component += 1) {
        const real = complexRealValues[offset + component]!;
        const imag = complexImagValues[offset + component]!;
        value += real * real + imag * imag;
      }
      value = Math.sqrt(value);
    } else {
      value = Math.hypot(
        complexRealValues[offset + componentIndex]!,
        complexImagValues[offset + componentIndex]!,
      );
    }
    if (Number.isFinite(value) && value > maximum) maximum = value;
  }
  const extent = Math.max(maximum, 1e-30);
  const range =
    componentIndex === null ? { max: extent, min: 0 } : { max: extent, min: -extent };
  byMode.set(colorMode, range);
  return range;
}

/**
 * Binds the shared phase cell and, unless the user fixed the range, replaces
 * the CPU carrier range with the phase-independent cycle envelope, so colors
 * keep one scale over the whole animation.
 */
function applyComplexPhaseBinding(
  buffer: ScalarColorBuffer,
  binding: Viewport3DComplexPhaseBinding,
  colorMode: string,
  explicitRange: ScalarRange | null,
): void {
  if (!explicitRange && buffer.complexRealValues && buffer.complexImagValues) {
    const envelopeRange = complexEnvelopeScalarRange(
      buffer.complexRealValues,
      buffer.complexImagValues,
      colorMode,
    );
    if (envelopeRange) buffer.range = envelopeRange;
  }
  buffer.complexPhaseRad = binding.phaseRad;
  if (binding.uniform) {
    buffer.complexPhaseUniform = binding.uniform;
  } else {
    delete buffer.complexPhaseUniform;
  }
  buffer.wavevectorKf = binding.wavevectorKf;
  buffer.cellOrigin = binding.cellOrigin;
  buffer.floquetSpatialConvention = binding.floquetSpatialConvention;
  buffer.phasorConvention = binding.phasorConvention;
}

function attachComplexShaderValuesByMode(
  scalarColorsByMode: Map<string, ScalarColorBuffer | null>,
  complexFieldVector: DecodedComplexFieldVector | null | undefined,
  targetNodeIndices: Uint32Array | null,
  vertexCount: number,
  binding: Viewport3DComplexPhaseBinding | null,
  explicitRanges: ReadonlyMap<string, ScalarRange> | undefined,
): void {
  if (!complexFieldVector || !binding) return;
  for (const [colorMode, buffer] of scalarColorsByMode) {
    attachComplexShaderValues(
      buffer,
      complexFieldVector,
      targetNodeIndices,
      vertexCount,
      binding,
      colorMode,
      explicitRanges?.get(colorMode) ?? null,
    );
  }
}

const complexShaderValueCache = new WeakMap<
  DecodedComplexFieldVector,
  Map<string, { complexImagValues: Float32Array; complexRealValues: Float32Array } | null>
>();

/**
 * Attaches the per-vertex real and imaginary parts once per complex field and
 * mapping. The arrays are cached, so rebuilding the render model for an
 * unrelated reason reuses them and the GPU upload is skipped.
 */
function attachComplexShaderValues(
  buffer: ScalarColorBuffer | null,
  complexFieldVector: DecodedComplexFieldVector,
  targetNodeIndices: Uint32Array | null,
  vertexCount: number,
  binding: Viewport3DComplexPhaseBinding,
  colorMode: string,
  explicitRange: ScalarRange | null,
): void {
  if (!buffer || complexFieldVector.pointCount <= 0) return;
  const fullTopologyField = complexFieldVector.pointCount === vertexCount;
  if (!fullTopologyField && !targetNodeIndices) return;
  if (targetNodeIndices && targetNodeIndices.length < complexFieldVector.pointCount) {
    return;
  }
  // Scoped indices are derived from the complex field's own node indices and
  // the vertex count, so (field, vertexCount, mapping kind) identifies them.
  const values = getCachedValue(
    complexShaderValueCache,
    complexFieldVector,
    `${vertexCount}:${fullTopologyField ? "full" : "scoped"}`,
    () =>
      buildComplexShaderValues(
        complexFieldVector,
        fullTopologyField ? null : targetNodeIndices,
        vertexCount,
      ),
    "viewport3d.render.complexShaderValueCache",
  );
  if (!values) return;
  buffer.complexRealValues = values.complexRealValues;
  buffer.complexImagValues = values.complexImagValues;
  applyComplexPhaseBinding(buffer, binding, colorMode, explicitRange);
}

function buildComplexShaderValues(
  complexFieldVector: DecodedComplexFieldVector,
  targetNodeIndices: Uint32Array | null,
  vertexCount: number,
): { complexImagValues: Float32Array; complexRealValues: Float32Array } {
  const complexRealValues = new Float32Array(vertexCount * 3);
  const complexImagValues = new Float32Array(vertexCount * 3);
  const componentCount = complexFieldVector.componentCount;

  for (
    let pointIndex = 0;
    pointIndex < complexFieldVector.pointCount;
    pointIndex += 1
  ) {
    const nodeIndex = targetNodeIndices
      ? targetNodeIndices[pointIndex] ?? -1
      : pointIndex;
    if (nodeIndex < 0 || nodeIndex >= vertexCount) continue;

    const target = nodeIndex * 3;
    const source = pointIndex * componentCount * 2;
    complexRealValues[target] = complexFieldVector.values[source] ?? 0;
    complexImagValues[target] = complexFieldVector.values[source + 1] ?? 0;
    if (componentCount > 1) {
      complexRealValues[target + 1] =
        complexFieldVector.values[source + 2] ?? 0;
      complexImagValues[target + 1] =
        complexFieldVector.values[source + 3] ?? 0;
    }
    if (componentCount > 2) {
      complexRealValues[target + 2] =
        complexFieldVector.values[source + 4] ?? 0;
      complexImagValues[target + 2] =
        complexFieldVector.values[source + 5] ?? 0;
    }
  }
  return { complexImagValues, complexRealValues };
}

function isFullTopologyFieldVector(
  fieldVector: Viewport3DFieldVector | null | undefined,
  topology: Viewport3DTopologyRenderModel<Viewport3DRenderablePart>,
): fieldVector is Viewport3DFieldVector {
  return Boolean(fieldVector) &&
    fieldVectorMatchesTopology(fieldVector, topology) &&
    fieldVectorUsesDirectNodeOrder(fieldVector, topology.nodeCount);
}

function buildCachedSurfaceFaceScalarColors(
  partModel: Viewport3DTopologyPartRenderModel<Viewport3DRenderablePart>,
  topology: Viewport3DTopologyRenderModel<Viewport3DRenderablePart>,
  fieldVector: Viewport3DFieldVector | null | undefined,
  colorMode: string | undefined,
  colorPalette: string | undefined,
  scalarRange?: ScalarRange | null,
  targetNodeIndices?: Uint32Array | null,
): ScalarColorBuffer | null {
  if (!fieldVector || !partModel.surfaceIndices) return null;

  return getCachedNestedFieldValue(
    mappedScalarColorCache,
    topology,
    fieldVector,
    [
      "surface-faces",
      partModel.part.id,
      partModel.surfaceIndices.length,
      partModel.surfaceIndices[0] ?? "none",
      partModel.surfaceIndices[partModel.surfaceIndices.length - 1] ?? "none",
      topology.nodeCount,
      nodeIndexMappingCacheKey(targetNodeIndices),
      colorMode ?? "magnitude",
      colorPalette ?? "viridis",
      scalarRangeCacheKey(scalarRange),
    ].join(":"),
    () =>
      buildSurfaceFaceScalarColors(
        fieldVector,
        partModel.surfaceIndices,
        topology.nodeCount,
        colorMode,
        colorPalette,
        scalarRange,
        Number.POSITIVE_INFINITY,
        targetNodeIndices,
      ),
    "viewport3d.render.surfaceFaceScalarColorCache",
  );
}

function buildCachedThicknessAverageZScalarColors(
  partModel: Viewport3DTopologyPartRenderModel<Viewport3DRenderablePart>,
  topology: Viewport3DTopologyRenderModel<Viewport3DRenderablePart>,
  fieldVector: Viewport3DFieldVector | null | undefined,
  colorMode: string | undefined,
  colorPalette: string | undefined,
  scalarRange?: ScalarRange | null,
  targetNodeIndices?: Uint32Array | null,
  projectionNodeMembership?: Viewport3DProjectionNodeMembership | null,
): ScalarColorBuffer | null {
  if (!fieldVector || !partModel.surfaceIndices) return null;

  return getCachedNestedFieldValue(
    mappedScalarColorCache,
    topology,
    fieldVector,
    [
      "thickness-average-z",
      partModel.part.id,
      partModel.surfaceIndices.length,
      partModel.surfaceIndices[0] ?? "none",
      partModel.surfaceIndices[partModel.surfaceIndices.length - 1] ?? "none",
      topology.nodeCount,
      topology.positions.length,
      nodeIndexMappingCacheKey(targetNodeIndices),
      projectionNodeMembership?.cacheKey ?? "all-nodes",
      colorMode ?? "magnitude",
      colorPalette ?? "viridis",
      scalarRangeCacheKey(scalarRange),
    ].join(":"),
    () =>
      buildThicknessAverageZScalarColors(
        fieldVector,
        topology.positions,
        partModel.surfaceIndices,
        topology.nodeCount,
        colorMode,
        colorPalette,
        scalarRange,
        Number.POSITIVE_INFINITY,
        targetNodeIndices,
        projectionNodeMembership,
      ),
    "viewport3d.render.thicknessAverageZScalarColorCache",
  );
}

function buildCachedMappedVertexScalarColors(
  topology: Viewport3DTopologyRenderModel<Viewport3DRenderablePart>,
  fieldVector: Viewport3DFieldVector | null | undefined,
  targetNodeIndices: Uint32Array | null | undefined,
  colorMode: string | undefined,
  colorPalette: string | undefined,
  scalarRange?: ScalarRange | null,
): ScalarColorBuffer | null {
  if (!fieldVector || !targetNodeIndices) return null;

  return getCachedNestedFieldValue(
    mappedScalarColorCache,
    topology,
    fieldVector,
    `${targetNodeIndices.length}:${topology.nodeCount}:${colorMode ?? "magnitude"}:${colorPalette ?? "viridis"}:${scalarRangeCacheKey(scalarRange)}:mapped`,
    () =>
      buildMappedVertexScalarColors(
        fieldVector,
        targetNodeIndices,
        topology.nodeCount,
        Number.POSITIVE_INFINITY,
        colorMode,
        colorPalette,
        scalarRange,
      ),
    "viewport3d.render.mappedScalarColorCache",
  );
}

function buildCachedVertexScalarColors(
  fieldVector: Viewport3DFieldVector | null | undefined,
  vertexCount: number,
  colorMode: string | undefined,
  colorPalette: string | undefined,
  scalarRange?: ScalarRange | null,
): ScalarColorBuffer | null {
  if (!fieldVector) return null;

  return getCachedValue(
    scalarColorCache,
    fieldVector,
    `${vertexCount}:${colorMode ?? "magnitude"}:${colorPalette ?? "viridis"}:${scalarRangeCacheKey(scalarRange)}`,
    () =>
      buildVertexScalarColors(
        fieldVector,
        vertexCount,
        undefined,
        colorMode,
        colorPalette,
        scalarRange,
      ),
    "viewport3d.render.scalarColorCache",
  );
}

function scalarRangeCacheKey(range: ScalarRange | null | undefined): string {
  if (
    !range ||
    !Number.isFinite(range.min) ||
    !Number.isFinite(range.max)
  ) {
    return "auto";
  }
  return `range=${range.min}:${range.max}`;
}

function nodeIndexMappingCacheKey(
  targetNodeIndices: ArrayLike<number> | null | undefined,
): string {
  if (!targetNodeIndices) return "identity";
  let hash = 2166136261;
  for (let index = 0; index < targetNodeIndices.length; index += 1) {
    hash ^= targetNodeIndices[index] ?? 0;
    hash = Math.imul(hash, 16777619);
  }
  return `${targetNodeIndices.length}:${hash >>> 0}`;
}

function intersectNodeSelections(
  selection: Viewport3DNodeSelection,
  includedSelection: Viewport3DNodeSelection,
  topology: Pick<Viewport3DPositionSource, "nodeCount">,
): Viewport3DNodeSelection {
  const includedNodeIndices = new Set(
    buildNodeSelectionIndices(includedSelection, topology) ?? [],
  );
  const selectedNodeCount = resolveNodeSelectionCount(selection, topology);
  if (selectedNodeCount <= 0 || includedNodeIndices.size === 0) {
    return { nodeCount: 0, nodeStart: 0 };
  }

  const nodeIndices: number[] = [];
  for (let offset = 0; offset < selectedNodeCount; offset += 1) {
    const nodeIndex = resolveNodeSelectionIndex(selection, offset);
    if (
      nodeIndex === null ||
      !Number.isInteger(nodeIndex) ||
      nodeIndex < 0 ||
      nodeIndex >= topology.nodeCount
    ) {
      continue;
    }
    if (includedNodeIndices.has(nodeIndex)) nodeIndices.push(nodeIndex);
  }

  return nodeIndices.length > 0
    ? { nodeIndices }
    : { nodeCount: 0, nodeStart: 0 };
}

function buildNodeIndexFieldValueResolver(
  targetNodeIndices: Uint32Array,
  nodeCount: number,
): Viewport3DVectorFieldValueResolver {
  const localIndexByGlobalNode = new Map<number, number>();
  for (
    let localIndex = 0;
    localIndex < targetNodeIndices.length;
    localIndex += 1
  ) {
    const globalNodeIndex = targetNodeIndices[localIndex] ?? -1;
    if (globalNodeIndex >= 0 && globalNodeIndex < nodeCount) {
      localIndexByGlobalNode.set(globalNodeIndex, localIndex);
    }
  }

  return (globalNodeIndex) => localIndexByGlobalNode.get(globalNodeIndex) ?? null;
}

function buildCachedPartVertexScalarColors(
  partModel: Viewport3DTopologyPartRenderModel<Viewport3DRenderablePart>,
  topology: Viewport3DTopologyRenderModel<Viewport3DRenderablePart>,
  fieldVector: Viewport3DFieldVector | null | undefined,
  targetNodeIndices: Uint32Array | null,
  colorMode: string | undefined,
  colorPalette: string | undefined,
  scalarRange?: ScalarRange | null,
): ScalarColorBuffer | null {
  if (!fieldVector) return null;
  if (
    fieldVectorMatchesTopology(fieldVector, topology) &&
    fieldVectorUsesDirectNodeOrder(fieldVector, topology.nodeCount)
  ) {
    return buildCachedVertexScalarColors(
      fieldVector,
      topology.nodeCount,
      colorMode,
      colorPalette,
      scalarRange,
    );
  }

  const resolvedNodeIndices =
    targetNodeIndices ?? resolveFieldVectorNodeIndices(fieldVector, topology);
  if (
    !resolvedNodeIndices ||
    resolvedNodeIndices.length !== fieldVector.pointCount
  ) {
    return null;
  }

  return getCachedNestedFieldValue(
    partScalarColorCache,
    partModel,
    fieldVector,
    `${topology.nodeCount}:${colorMode ?? "magnitude"}:${colorPalette ?? "viridis"}:${scalarRangeCacheKey(scalarRange)}:scoped`,
    () =>
      buildMappedVertexScalarColors(
        fieldVector,
        resolvedNodeIndices,
        topology.nodeCount,
        undefined,
        colorMode,
        colorPalette,
        scalarRange,
      ),
    "viewport3d.render.partScalarColorCache",
  );
}

function buildNodeSelectionIndices(
  selection: Viewport3DNodeSelection,
  topology: Pick<Viewport3DPositionSource, "nodeCount">,
): Uint32Array | null {
  const selectedNodeCount = resolveNodeSelectionCount(selection, topology);
  if (selectedNodeCount <= 0) return null;

  const indices: number[] = [];
  for (let offset = 0; offset < selectedNodeCount; offset += 1) {
    const nodeIndex = resolveNodeSelectionIndex(selection, offset);
    if (
      nodeIndex !== null &&
      Number.isInteger(nodeIndex) &&
      nodeIndex >= 0 &&
      nodeIndex < topology.nodeCount
    ) {
      indices.push(nodeIndex);
    }
  }

  return indices.length > 0 ? Uint32Array.from(indices) : null;
}

function resolveLegacyPartFieldNodeIndices(
  fieldVector: Viewport3DFieldVector,
  partModel: Viewport3DTopologyPartRenderModel<Viewport3DRenderablePart>,
  topology: Viewport3DTopologyRenderModel<Viewport3DRenderablePart>,
): Uint32Array | null {
  if (
    fieldVector.pointCount <= 0 ||
    fieldVector.indexing === "explicit_node_indices" ||
    fieldVector.indexing === "sampled_node_indices"
  ) {
    return null;
  }
  const nodeIndices = buildNodeSelectionIndices(partModel.fullNodeSelection, topology);
  return nodeIndices && nodeIndices.length === fieldVector.pointCount
    ? nodeIndices
    : null;
}

function nodeIndicesToSelection(
  nodeIndices: Uint32Array,
): Viewport3DNodeSelection {
  return { nodeIndices: Array.from(nodeIndices) };
}

function resolveFieldVectorNodeIndices(
  fieldVector: Viewport3DFieldVector | null | undefined,
  topology: Viewport3DTopologyRenderModel<Viewport3DRenderablePart>,
): Uint32Array | null {
  if (!fieldVector || fieldVector.pointCount <= 0) return null;
  if (!fieldVectorMatchesTopology(fieldVector, topology)) return null;
  const nodeIndices = fieldVector.nodeIndices;
  if (!nodeIndices || nodeIndices.length !== fieldVector.pointCount) {
    return null;
  }

  const resolved = new Uint32Array(nodeIndices.length);
  for (let index = 0; index < nodeIndices.length; index += 1) {
    const nodeIndex = nodeIndices[index];
    if (
      nodeIndex === undefined ||
      !Number.isInteger(nodeIndex) ||
      nodeIndex < 0 ||
      nodeIndex >= topology.nodeCount
    ) {
      return null;
    }
    resolved[index] = nodeIndex;
  }
  return resolved;
}

function fieldVectorMatchesTopology(
  fieldVector: Viewport3DFieldVector | null | undefined,
  topology: Viewport3DTopologyRenderModel<Viewport3DRenderablePart>,
): boolean {
  if (!fieldVector) return false;
  return resolveViewport3DFieldDomainCompatibility({
      domain: {
        domainGenerationId: topology.meshGenerationId,
        meshTopologyHash: topology.meshTopologyHash,
        meshTopologyRevision: revisionToString(topology.meshRevision),
        pointCount: topology.nodeCount,
      },
    field: fieldVector,
  }).status !== "mismatch";
}

function buildCachedFullVectorSegments(
  topology: Viewport3DTopologyRenderModel<Viewport3DRenderablePart>,
  fieldVector: Viewport3DFieldVector | null | undefined,
  scale: number,
  budget: number,
  vectorOptions: Viewport3DVectorSegmentOptions = {},
): Viewport3DVectorSegmentBuild | null {
  if (!fieldVector || budget <= 0) return null;

  const anchorMode = vectorOptions.anchorMode ?? "center";
  const surfaceOffsetEnabled = vectorOptions.surfaceOffsetEnabled === true;
  const surfaceOffsetScale = vectorOptions.surfaceOffsetScale ?? 0;
  return getCachedNestedFieldValue(
    fullVectorSegmentCache,
    topology,
    fieldVector,
    `${scale}:${budget}:${vectorOptions.vectorGlyphLengthScale ?? "scale"}:${vectorOptions.vectorGlyphScope ?? "full"}:${anchorMode}:${surfaceOffsetEnabled}:${surfaceOffsetScale}`,
    () =>
      buildVectorLineSegmentsFromPositions(
        topology,
        fieldVector,
        scale,
        budget,
        vectorOptions,
      ),
    "viewport3d.render.fullVectorSegmentCache",
  );
}

function buildCachedPartVectorSegments(
  partModel: Viewport3DTopologyPartRenderModel<Viewport3DRenderablePart>,
  topology: Viewport3DTopologyRenderModel<Viewport3DRenderablePart>,
  fieldVector: Viewport3DFieldVector | null | undefined,
  vectorSelection: Viewport3DNodeSelection,
  vectorScope: "surface" | "full",
  scale: number,
  budget: number,
  vectorOptions: Viewport3DVectorSegmentOptions = {},
  fieldValueResolver: Viewport3DVectorFieldValueResolver | null = null,
): Viewport3DVectorSegmentBuild | null {
  if (!fieldVector || budget <= 0) return null;

  const anchorMode = vectorOptions.anchorMode ?? "center";
  const surfaceOffsetEnabled = vectorOptions.surfaceOffsetEnabled === true;
  const surfaceOffsetScale = vectorOptions.surfaceOffsetScale ?? 0;
  const fieldValueMode = fieldValueResolver ? "scoped" : "full";
  return getCachedNestedFieldValue(
    partVectorSegmentCache,
    partModel,
    fieldVector,
    `${vectorScope}:${fieldValueMode}:${scale}:${budget}:${vectorOptions.vectorGlyphLengthScale ?? "scale"}:${vectorOptions.vectorGlyphScope ?? vectorScope}:${anchorMode}:${surfaceOffsetEnabled}:${surfaceOffsetScale}`,
    () =>
      buildVectorLineSegmentsForNodeSelectionFromPositions(
        topology,
        fieldVector,
        vectorSelection,
        scale,
        budget,
        vectorOptions,
        fieldValueResolver,
      ),
    "viewport3d.render.partVectorSegmentCache",
  );
}

function getCachedValue<TKey extends object, TValue>(
  cache: WeakMap<TKey, Map<string, TValue>>,
  owner: TKey,
  key: string,
  build: () => TValue,
  statsId?: string,
): TValue {
  let entries = cache.get(owner);
  if (!entries) {
    entries = new Map<string, TValue>();
    cache.set(owner, entries);
  }

  if (entries.has(key)) {
    recordVisualizationDebugPerformanceMetric("cacheHits");
    const value = entries.get(key) as TValue;
    entries.delete(key);
    entries.set(key, value);
    return value;
  }

  recordVisualizationDebugPerformanceMetric("cacheMisses");
  const value = build();
  entries.set(key, value);
  recordRenderCacheInsert(statsId, value);
  evictOldestRenderCacheEntries(entries, statsId);
  return value;
}

function getCachedNestedFieldValue<TOwner extends object, TValue>(
  cache: WeakMap<
    TOwner,
    WeakMap<Viewport3DFieldVector, Map<string, TValue>>
  >,
  owner: TOwner,
  fieldVector: Viewport3DFieldVector,
  key: string,
  build: () => TValue,
  statsId?: string,
): TValue {
  let fieldCache = cache.get(owner);
  if (!fieldCache) {
    fieldCache = new WeakMap<Viewport3DFieldVector, Map<string, TValue>>();
    cache.set(owner, fieldCache);
  }

  return getCachedValue(fieldCache, fieldVector, key, build, statsId);
}

function evictOldestRenderCacheEntries<TValue>(
  entries: Map<string, TValue>,
  statsId: string | undefined,
  maxEntries = RENDER_CACHE_MAX_ENTRIES_PER_OWNER,
  maxBytes = RENDER_CACHE_MAX_BYTES_PER_OWNER,
): void {
  while (
    entries.size > maxEntries ||
    renderCacheEntriesByteLength(entries) > maxBytes
  ) {
    const oldestKey = entries.keys().next().value;
    if (oldestKey === undefined) return;
    const value = entries.get(oldestKey);
    entries.delete(oldestKey);
    recordVisualizationDebugPerformanceMetric("cacheEvictions");
    recordRenderCacheEviction(statsId, value);
  }
}

export function evictViewport3DRenderCacheEntriesForTests(
  entries: Map<string, unknown>,
  maxEntries: number,
  maxBytes: number,
): void {
  evictOldestRenderCacheEntries(entries, undefined, maxEntries, maxBytes);
}

function renderCacheEntriesByteLength<TValue>(
  entries: Map<string, TValue>,
): number {
  return [...entries.values()].reduce(
    (total, value) => total + estimateRenderCacheValueByteLength(value),
    0,
  );
}

function recordRenderCacheInsert(statsId: string | undefined, value: unknown) {
  const counter = statsId ? renderCacheCounters.get(statsId) : null;
  if (!counter) return;
  counter.entryCount += 1;
  counter.byteLength += estimateRenderCacheValueByteLength(value);
}

function recordRenderCacheEviction(statsId: string | undefined, value: unknown) {
  const counter = statsId ? renderCacheCounters.get(statsId) : null;
  if (!counter) return;
  counter.entryCount = Math.max(0, counter.entryCount - 1);
  counter.byteLength = Math.max(
    0,
    counter.byteLength - estimateRenderCacheValueByteLength(value),
  );
}

function estimateRenderCacheValueByteLength(value: unknown): number {
  if (!value) return 0;
  if (ArrayBuffer.isView(value)) return value.byteLength;
  if (typeof value !== "object") return 0;

  const segmentBuild = value as Partial<Viewport3DVectorSegmentBuild>;
  if (segmentBuild.segments && segmentBuild.nodeIndices) {
    return segmentBuild.segments.byteLength + segmentBuild.nodeIndices.byteLength +
      (segmentBuild.valueIndices?.byteLength ?? 0);
  }

  const maybeDecodedFieldVector = value as Partial<Viewport3DFieldVector>;
  if (ArrayBuffer.isView(maybeDecodedFieldVector.values)) {
    return maybeDecodedFieldVector.values.byteLength;
  }

  const maybeScalarColorBuffer = value as Partial<ScalarColorBuffer>;
  return (
    (maybeScalarColorBuffer.colors?.byteLength ?? 0) +
    (maybeScalarColorBuffer.complexImagValues?.byteLength ?? 0) +
    (maybeScalarColorBuffer.complexRealValues?.byteLength ?? 0) +
    (maybeScalarColorBuffer.scalarValues?.byteLength ?? 0) +
    (maybeScalarColorBuffer.vectorValues?.byteLength ?? 0)
  );
}

export function getViewport3DRenderCacheStats(): MemoryBudgetEntry[] {
  return VIEWPORT_3D_RENDER_CACHE_DEFINITIONS.map(([id]) => {
    const counter = renderCacheCounters.get(id);
    return {
      byteLength: counter?.byteLength ?? 0,
      category: "render-buffer",
      createdAtMs: 0,
      entryCount: counter?.entryCount ?? 0,
      id,
      label: counter?.label ?? id,
      maxBytes: RENDER_CACHE_MAX_BYTES_PER_OWNER,
      owner: "viewport-3d",
      releaseReason: null,
    };
  });
}

export function viewport3DFieldRenderOptionsNeedFieldData(
  options: Viewport3DFieldRenderOptions = {},
): boolean {
  if (options.scalarColorsVisible !== false) return true;
  if (
    (options.fullVectorBudget ?? DEFAULT_VIEWPORT_3D_VECTOR_GLYPH_BUDGET) > 0
  ) {
    return true;
  }
  if (!options.partVectorBudgets) return true;

  for (const budget of options.partVectorBudgets.values()) {
    if (budget > 0) return true;
  }

  for (const plan of options.targetRenderPlans?.values() ?? []) {
    if (!plan.visible) continue;
    if (plan.shader.visible && plan.shader.scalarColorMode) return true;
    if (plan.vectors.visible && plan.vectors.budget > 0) return true;
  }

  return false;
}

export function resolveViewport3DMaxVectorGlyphs(
  state: Viewport3DVectorBudgetState | null | undefined,
  fallback = DEFAULT_VIEWPORT_3D_VECTOR_GLYPH_BUDGET,
): number {
  const maxGlyphs =
    state?.sampling?.max_glyphs ??
    state?.layers?.vectors?.density ??
    state?.vector_density ??
    fallback;
  return Math.max(0, Math.floor(maxGlyphs));
}

export function distributeVectorGlyphBudget(
  targets: readonly Viewport3DVectorBudgetTarget[],
  maxGlyphs: number,
): Map<string, number> {
  const budget = Math.max(0, Math.floor(maxGlyphs));
  const visibleTargets = targets.reduce<Viewport3DVectorBudgetTarget[]>(
    (accumulator, target) => {
      if (!target.visible || target.nodeCount <= 0) return accumulator;
      accumulator.push({
        ...target,
        nodeCount: Math.max(1, Math.floor(target.nodeCount)),
      });
      return accumulator;
    },
    [],
  );
  const result = new Map<string, number>();
  if (budget === 0 || visibleTargets.length === 0) return result;

  const totalWeight = visibleTargets.reduce(
    (sum, target) => sum + target.nodeCount,
    0,
  );
  let allocated = 0;

  for (const target of visibleTargets) {
    const targetBudget = Math.floor((budget * target.nodeCount) / totalWeight);
    if (targetBudget > 0) {
      result.set(target.id, targetBudget);
      allocated += targetBudget;
    }
  }

  let remaining = budget - allocated;
  const byWeight = visibleTargets.toSorted((left, right) =>
    right.nodeCount === left.nodeCount
      ? left.id.localeCompare(right.id)
      : right.nodeCount - left.nodeCount,
  );

  for (const target of byWeight) {
    if (remaining <= 0) break;
    result.set(target.id, (result.get(target.id) ?? 0) + 1);
    remaining -= 1;
  }

  return result;
}

export function buildPartSurfaceIndices(
  part: Viewport3DSurfacePart,
  topology: DecodedTopology,
): Uint32Array | null {
  return getCachedPartTopologyValue(
    partSurfaceIndexCache,
    topology,
    part,
    "fullmag.viewport3d.buildPartSurfaceIndices",
    () => buildPartSurfaceIndicesUncached(part, topology),
  );
}

export function buildPartVolumeEdgeIndices(
  part: Viewport3DSurfacePart,
  topology: DecodedTopology,
): Uint32Array | null {
  return getCachedPartTopologyValue(
    partVolumeEdgeIndexCache,
    topology,
    part,
    "fullmag.viewport3d.buildPartVolumeEdgeIndices",
    () => buildPartVolumeEdgeIndicesUncached(part, topology),
  );
}

function buildPartTopologyModel(
  part: Viewport3DSurfacePart,
  topology: DecodedTopology,
  fallbackVolumeEdgeIndices: (() => Uint32Array | null) | null = null,
  supplementalSurfaceParts: readonly Viewport3DSurfacePart[] = [],
  preparedIndices: Viewport3DPreparedPartTopologyIndices | null = null,
  topologyIndexPending = false,
): Pick<
  Viewport3DTopologyPartRenderModel,
  | "edgeIndices"
  | "surfaceIndices"
  | "surfaceTriangleCellTypes"
  | "surfaceTriangleFacetIndices"
  | "surfaceTriangleGlobalCellOrdinals"
  | "surfaceNodeIndices"
  | "surfaceNodeSelection"
  | "volumeEdgeIndices"
> {
  const surfaceIndices = lazyValue(() =>
    preparedIndices
      ? preparedIndices.surfaceIndices
      : topologyIndexPending
        ? null
        : buildCachedPartSurfaceIndicesWithSupplemental(
            part,
            topology,
            supplementalSurfaceParts,
          ),
  );
  const edgeIndices = lazyValue(() =>
    preparedIndices
      ? preparedIndices.edgeIndices
      : topologyIndexPending
        ? null
        : buildCachedPartSurfaceEdgeIndicesWithSupplemental(
            part,
            topology,
            supplementalSurfaceParts,
            surfaceIndices(),
          ),
  );
  const surfaceTriangleFacetIndices = lazyValue(() =>
    preparedIndices
      ? preparedIndices.surfaceTriangleFacetIndices
      : topologyIndexPending
        ? null
        : buildPartSurfaceTriangleFacetIndicesWithSupplemental(
            part,
            topology,
            supplementalSurfaceParts,
            surfaceIndices(),
          ),
  );
  const surfaceTriangleCellTypes = lazyValue(() =>
    preparedIndices ? preparedIndices.surfaceTriangleCellTypes : null,
  );
  const surfaceTriangleGlobalCellOrdinals = lazyValue(() =>
    preparedIndices
      ? preparedIndices.surfaceTriangleGlobalCellOrdinals
      : null,
  );
  const surfaceNodeSelection = lazyValue(() => {
    if (preparedIndices) return preparedIndices.surfaceNodeSelection;
    if (part.surface_node_indices != null) {
      return { nodeIndices: Array.from(part.surface_node_indices) };
    }
    if (topologyIndexPending) return null;
    const indices = surfaceIndices();
    const nodeIndices = buildCachedSurfaceNodeIndices(indices);
    return nodeIndices ? { nodeIndices: Array.from(nodeIndices) } : null;
  });
  const surfaceNodeIndices = lazyValue(() => {
    if (preparedIndices) return preparedIndices.surfaceNodeIndices;
    if (part.surface_node_indices != null) {
      return Uint32Array.from(part.surface_node_indices);
    }
    if (topologyIndexPending) return null;
    const indices = surfaceIndices();
    return buildCachedSurfaceNodeIndices(indices);
  });
  const volumeEdgeIndices = lazyValue(
    () =>
      preparedIndices
        ? preparedIndices.volumeEdgeIndices
        : topologyIndexPending
          ? null
          : buildPartVolumeEdgeIndices(part, topology) ??
            fallbackVolumeEdgeIndices?.() ??
            null,
  );
  return {
    get edgeIndices() {
      return edgeIndices();
    },
    get surfaceIndices() {
      return surfaceIndices();
    },
    get surfaceTriangleCellTypes() {
      return surfaceTriangleCellTypes();
    },
    get surfaceTriangleFacetIndices() {
      return surfaceTriangleFacetIndices();
    },
    get surfaceTriangleGlobalCellOrdinals() {
      return surfaceTriangleGlobalCellOrdinals();
    },
    get surfaceNodeIndices() {
      return surfaceNodeIndices();
    },
    get surfaceNodeSelection() {
      return surfaceNodeSelection();
    },
    get volumeEdgeIndices() {
      return volumeEdgeIndices();
    },
  };
}

function buildCachedPartSurfaceEdgeIndicesWithSupplemental(
  part: Viewport3DSurfacePart,
  topology: DecodedTopology,
  supplementalSurfaceParts: readonly Viewport3DSurfacePart[],
  surfaceIndices: Uint32Array | null,
): Uint32Array | null {
  if (!surfaceIndices) return null;
  if (surfaceEdgeIndexCache.has(surfaceIndices)) {
    return surfaceEdgeIndexCache.get(surfaceIndices) ?? null;
  }
  const edges = measureViewport3DTopologyBuild(
    "fullmag.viewport3d.buildPartSurfaceEdgeIndices",
    () =>
      buildPartSurfaceEdgeIndicesWithSupplemental(
        part,
        topology,
        supplementalSurfaceParts,
      ),
  );
  surfaceEdgeIndexCache.set(surfaceIndices, edges);
  return edges;
}

function buildCachedPartSurfaceIndicesWithSupplemental(
  part: Viewport3DSurfacePart,
  topology: DecodedTopology,
  supplementalSurfaceParts: readonly Viewport3DSurfacePart[],
): Uint32Array | null {
  if (supplementalSurfaceParts.length === 0) {
    return buildPartSurfaceIndices(part, topology);
  }
  return buildPartSurfaceIndicesWithSupplementalUncached(
    part,
    topology,
    supplementalSurfaceParts,
  );
}

export function resolveDomainBounds(
  meta: DomainMetaResource | null | undefined,
): Viewport3DBounds | null {
  const min = meta?.bounds.min;
  const max = meta?.bounds.max;
  if (!min || !max || min.length < 3 || max.length < 3) {
    return null;
  }

  return boundsFromMinMax(
    [min[0] ?? 0, min[1] ?? 0, min[2] ?? 0],
    [max[0] ?? 0, max[1] ?? 0, max[2] ?? 0],
  );
}

export function resolveUniverseBounds(
  universe: UniverseResource | null | undefined,
): Viewport3DBounds | null {
  if (!universe) return null;

  return (
    boundsFromUniverseConfig(universe.universe) ??
    boundsFromUniverseConfig(universe.study_universe_mesh) ??
    boundsFromOptionalMinMax(
      universe.object_bounds_min,
      universe.object_bounds_max,
    )
  );
}

export function resolveTopologyBounds(
  topology: DecodedTopology | null | undefined,
): Viewport3DBounds | null {
  if (!topology || topology.positions.length < 3) {
    return null;
  }

  const min: [number, number, number] = [Infinity, Infinity, Infinity];
  const max: [number, number, number] = [-Infinity, -Infinity, -Infinity];

  for (const positions of [topology.positions, topology.quadraticGeometry?.pointsM]) {
    if (!positions) continue;
    for (let i = 0; i < positions.length; i += 3) {
      for (let axis = 0; axis < 3; axis++) {
        min[axis] = Math.min(min[axis], positions[i + axis]);
        max[axis] = Math.max(max[axis], positions[i + axis]);
      }
    }
  }

  return boundsFromMinMax(min, max);
}

export function combineViewport3DBounds(
  boundsList: Array<Viewport3DBounds | null | undefined>,
): Viewport3DBounds | null {
  const validBounds = boundsList.filter(
    (entry): entry is Viewport3DBounds => Boolean(entry),
  );
  if (!validBounds.length) return null;

  const min = validBounds.reduce<[number, number, number]>(
    (current, bounds) => [
      Math.min(current[0], bounds.center[0] - bounds.size[0] / 2),
      Math.min(current[1], bounds.center[1] - bounds.size[1] / 2),
      Math.min(current[2], bounds.center[2] - bounds.size[2] / 2),
    ],
    [Infinity, Infinity, Infinity],
  );
  const max = validBounds.reduce<[number, number, number]>(
    (current, bounds) => [
      Math.max(current[0], bounds.center[0] + bounds.size[0] / 2),
      Math.max(current[1], bounds.center[1] + bounds.size[1] / 2),
      Math.max(current[2], bounds.center[2] + bounds.size[2] / 2),
    ],
    [-Infinity, -Infinity, -Infinity],
  );

  return boundsFromMinMax(min, max);
}

export function buildVectorLineSegments(
  topology: DecodedTopology | null | undefined,
  fieldVector: Viewport3DFieldVector | null | undefined,
  scale: number,
  maxVectors = 2048,
  options: Viewport3DVectorSegmentOptions = {},
): Float32Array | null {
  if (!topology) return null;
  return buildVectorLineSegmentsFromPositions(
    topology,
    fieldVector,
    scale,
    maxVectors,
    {
      ...options,
      surfaceTriangleIndices:
        options.surfaceTriangleIndices ?? topology.boundaryFaces,
    },
  )?.segments ?? null;
}

/** Number of floats per vector segment: [sx,sy,sz, ex,ey,ez, relMag] */
const VECTOR_SEGMENT_STRIDE = 7;
const VECTOR_SCALE_SAMPLE_LIMIT = 512;
const VECTOR_LOCAL_SPACING_RATIO = 0.9;

export function resolveViewport3DVectorSegmentScale(
  topology: Viewport3DPositionSource,
  requestedScale: number,
  nodeSelection?: Viewport3DNodeSelection | null,
): number {
  const safeScale = Math.max(requestedScale, 1e-12);
  const selectedNodeCount = Math.max(
    0,
    Math.floor(resolveNodeSelectionCount(nodeSelection, topology)),
  );
  if (selectedNodeCount <= 1) return safeScale;

  const sampleCount = Math.min(selectedNodeCount, VECTOR_SCALE_SAMPLE_LIMIT);
  const stride = Math.max(1, Math.floor(selectedNodeCount / sampleCount));
  const min: [number, number, number] = [Infinity, Infinity, Infinity];
  const max: [number, number, number] = [-Infinity, -Infinity, -Infinity];
  let acceptedSamples = 0;

  for (let sample = 0; sample < sampleCount; sample += 1) {
    const pointIndex = resolveNodeSelectionIndex(nodeSelection, sample * stride);
    if (pointIndex === null || pointIndex >= topology.nodeCount) continue;

    const positionOffset = pointIndex * 3;
    const x = topology.positions[positionOffset] ?? 0;
    const y = topology.positions[positionOffset + 1] ?? 0;
    const z = topology.positions[positionOffset + 2] ?? 0;
    min[0] = Math.min(min[0], x);
    min[1] = Math.min(min[1], y);
    min[2] = Math.min(min[2], z);
    max[0] = Math.max(max[0], x);
    max[1] = Math.max(max[1], y);
    max[2] = Math.max(max[2], z);
    acceptedSamples += 1;
  }

  if (acceptedSamples <= 1) return safeScale;

  const maxExtent = Math.max(
    max[0] - min[0],
    max[1] - min[1],
    max[2] - min[2],
  );
  if (!Number.isFinite(maxExtent) || maxExtent <= 0) return safeScale;

  const approximateSpacing =
    maxExtent / Math.cbrt(Math.max(selectedNodeCount, 1));
  const localCap = Math.max(
    approximateSpacing * VECTOR_LOCAL_SPACING_RATIO,
    1e-12,
  );
  return Math.min(safeScale, localCap);
}

function buildVectorLineSegmentsFromPositions(
  topology: Viewport3DPositionSource,
  fieldVector: Viewport3DFieldVector | null | undefined,
  scale: number,
  maxVectors = 2048,
  options: Viewport3DVectorSegmentOptions = {},
): Viewport3DVectorSegmentBuild | null {
  if (
    !fieldVector ||
    fieldVector.nComp !== 3 ||
    fieldVector.pointCount === 0 ||
    topology.nodeCount === 0
  ) {
    return null;
  }

  const vectorCount = Math.min(
    topology.nodeCount,
    fieldVector.pointCount,
    maxVectors,
  );
  const stride = Math.max(
    1,
    Math.floor(Math.min(topology.nodeCount, fieldVector.pointCount) / vectorCount),
  );

  // First pass: compute maximum magnitude for relative-magnitude channel.
  let maxMag = 0;
  let renderedGlyphCount = 0;
  for (let vector = 0; vector < vectorCount; vector += 1) {
    const valueOffset = vector * stride * fieldVector.nComp;
    const vx = fieldVector.values[valueOffset] ?? 0;
    const vy = fieldVector.values[valueOffset + 1] ?? 0;
    const vz = fieldVector.values[valueOffset + 2] ?? 0;
    const mag = Math.hypot(vx, vy, vz);
    if (mag > maxMag) maxMag = mag;
    if (mag > 0) renderedGlyphCount += 1;
  }
  if (renderedGlyphCount === 0) return null;
  const scaleMag = Math.max(maxMag, 1e-12);
  const requestedScale = options.vectorGlyphLengthScale === undefined
    ? scale
    : resolveViewport3DAdaptiveVectorGlyphLength({
        boundsSize: resolveNodeSelectionBoundsSize(null, topology),
        glyphCount: renderedGlyphCount,
        lengthScale: options.vectorGlyphLengthScale,
        scope: options.vectorGlyphScope ?? "full",
      });
  const effectiveScale = options.vectorGlyphLengthScale === undefined
    ? resolveViewport3DVectorSegmentScale(topology, requestedScale)
    : Math.max(requestedScale, 1e-12);
  const anchorMode = options.anchorMode ?? "center";
  const surfaceOffsetEnabled = options.surfaceOffsetEnabled === true;
  const surfaceOffsetScale = Math.max(options.surfaceOffsetScale ?? 0, 0);
  const surfaceNormals =
    surfaceOffsetEnabled
      ? cachedAveragedSurfaceNodeNormals(
          topology,
          options.surfaceTriangleIndices,
        )
      : null;
  const surfaceOffsetDistance = resolveVectorSurfaceOffsetDistance(
    effectiveScale,
    anchorMode,
    surfaceOffsetEnabled,
    surfaceOffsetScale,
  );

  const segments = new Float32Array(vectorCount * VECTOR_SEGMENT_STRIDE);
  const nodeIndices = new Uint32Array(vectorCount);
  let visibleVectorCount = 0;

  for (let vector = 0; vector < vectorCount; vector += 1) {
    const pointIndex = vector * stride;
    const positionOffset = pointIndex * 3;
    const valueOffset = pointIndex * fieldVector.nComp;
    const x = topology.positions[positionOffset] ?? 0;
    const y = topology.positions[positionOffset + 1] ?? 0;
    const z = topology.positions[positionOffset + 2] ?? 0;
    const vx = fieldVector.values[valueOffset] ?? 0;
    const vy = fieldVector.values[valueOffset + 1] ?? 0;
    const vz = fieldVector.values[valueOffset + 2] ?? 0;
    const length = Math.hypot(vx, vy, vz);
    if (length === 0) continue; // skip zero-magnitude nodes (no visible vector)
    const target = visibleVectorCount * VECTOR_SEGMENT_STRIDE;
    const ux = vx / length;
    const uy = vy / length;
    const uz = vz / length;
    const halfScale = effectiveScale / 2;
    const [ax, ay, az] = offsetVectorAnchor(
      x,
      y,
      z,
      pointIndex,
      surfaceNormals,
      surfaceOffsetDistance,
    );

    if (anchorMode === "tail") {
      segments[target] = ax;
      segments[target + 1] = ay;
      segments[target + 2] = az;
      segments[target + 3] = ax + ux * effectiveScale;
      segments[target + 4] = ay + uy * effectiveScale;
      segments[target + 5] = az + uz * effectiveScale;
    } else {
      segments[target] = ax - ux * halfScale;
      segments[target + 1] = ay - uy * halfScale;
      segments[target + 2] = az - uz * halfScale;
      segments[target + 3] = ax + ux * halfScale;
      segments[target + 4] = ay + uy * halfScale;
      segments[target + 5] = az + uz * halfScale;
    }
    segments[target + 6] = length / scaleMag; // relative magnitude [0..1]
    nodeIndices[visibleVectorCount] = pointIndex;
    visibleVectorCount += 1;
  }

  return visibleVectorCount > 0
    ? { segments: segments.slice(0, visibleVectorCount * VECTOR_SEGMENT_STRIDE),
        nodeIndices: nodeIndices.slice(0, visibleVectorCount) }
    : null;
}

export function buildVectorLineSegmentsForNodeSelection(
  topology: DecodedTopology | null | undefined,
  fieldVector: Viewport3DFieldVector | null | undefined,
  nodeSelection: Viewport3DNodeSelection | null | undefined,
  scale: number,
  maxVectors = 2048,
  options: Viewport3DVectorSegmentOptions = {},
): Float32Array | null {
  if (!topology) return null;
  return buildVectorLineSegmentsForNodeSelectionFromPositions(
    topology,
    fieldVector,
    nodeSelection,
    scale,
    maxVectors,
    {
      ...options,
      surfaceTriangleIndices:
        options.surfaceTriangleIndices ?? topology.boundaryFaces,
    },
  )?.segments ?? null;
}

function buildVectorLineSegmentsForNodeSelectionFromPositions(
  topology: Viewport3DPositionSource,
  fieldVector: Viewport3DFieldVector | null | undefined,
  nodeSelection: Viewport3DNodeSelection | null | undefined,
  scale: number,
  maxVectors = 2048,
  options: Viewport3DVectorSegmentOptions = {},
  fieldValueResolver: Viewport3DVectorFieldValueResolver | null = null,
): Viewport3DVectorSegmentBuild | null {
  if (
    !fieldVector ||
    fieldVector.nComp !== 3 ||
    fieldVector.pointCount === 0 ||
    topology.nodeCount === 0
  ) {
    return null;
  }

  const totalSelectedNodes = resolveNodeSelectionCount(nodeSelection, topology);
  if (totalSelectedNodes <= 0) {
    return null;
  }

  const vectorCount = Math.min(totalSelectedNodes, maxVectors);
  const stride = Math.max(1, Math.floor(totalSelectedNodes / vectorCount));
  const samples: Array<{
    pointIndex: number;
    valuePointIndex: number;
  }> = [];

  for (let vector = 0; vector < vectorCount; vector += 1) {
    const selectedOffset = vector * stride;
    const pointIndex = resolveNodeSelectionIndex(
      nodeSelection,
      selectedOffset,
    );
    if (pointIndex === null || pointIndex >= topology.nodeCount) {
      continue;
    }
    const valuePointIndex = fieldValueResolver
      ? fieldValueResolver(pointIndex, selectedOffset)
      : pointIndex;
    if (valuePointIndex === null) {
      continue;
    }
    if (valuePointIndex < 0 || valuePointIndex >= fieldVector.pointCount) {
      continue;
    }
    samples.push({ pointIndex, valuePointIndex });
  }

  if (samples.length === 0) {
    return null;
  }

  // First pass: compute maximum magnitude for relative-magnitude channel.
  let maxMag = 0;
  let renderedGlyphCount = 0;
  for (const sample of samples) {
    const valueOffset = sample.valuePointIndex * fieldVector.nComp;
    const vx = fieldVector.values[valueOffset] ?? 0;
    const vy = fieldVector.values[valueOffset + 1] ?? 0;
    const vz = fieldVector.values[valueOffset + 2] ?? 0;
    const mag = Math.hypot(vx, vy, vz);
    if (mag > maxMag) maxMag = mag;
    if (mag > 0) renderedGlyphCount += 1;
  }
  if (renderedGlyphCount === 0) return null;
  const scaleMag = Math.max(maxMag, 1e-12);
  const requestedScale = options.vectorGlyphLengthScale === undefined
    ? scale
    : resolveViewport3DAdaptiveVectorGlyphLength({
        boundsSize: resolveNodeSelectionBoundsSize(nodeSelection, topology),
        glyphCount: renderedGlyphCount,
        lengthScale: options.vectorGlyphLengthScale,
        scope: options.vectorGlyphScope ?? "full",
      });
  const effectiveScale = options.vectorGlyphLengthScale === undefined
    ? resolveViewport3DVectorSegmentScale(
        topology,
        requestedScale,
        nodeSelection,
      )
    : Math.max(requestedScale, 1e-12);
  const anchorMode = options.anchorMode ?? "center";
  const surfaceOffsetEnabled = options.surfaceOffsetEnabled === true;
  const surfaceOffsetScale = Math.max(options.surfaceOffsetScale ?? 0, 0);
  const surfaceNormals =
    surfaceOffsetEnabled
      ? cachedAveragedSurfaceNodeNormals(
          topology,
          options.surfaceTriangleIndices,
        )
      : null;
  const surfaceOffsetDistance = resolveVectorSurfaceOffsetDistance(
    effectiveScale,
    anchorMode,
    surfaceOffsetEnabled,
    surfaceOffsetScale,
  );

  const segments = new Float32Array(samples.length * VECTOR_SEGMENT_STRIDE);
  const nodeIndices = new Uint32Array(samples.length);
  const valueIndices = new Uint32Array(samples.length);
  let visibleVectorCount = 0;

  for (let vector = 0; vector < samples.length; vector += 1) {
    const sample = samples[vector];
    if (!sample) continue;
    const positionOffset = sample.pointIndex * 3;
    const valueOffset = sample.valuePointIndex * fieldVector.nComp;
    const x = topology.positions[positionOffset] ?? 0;
    const y = topology.positions[positionOffset + 1] ?? 0;
    const z = topology.positions[positionOffset + 2] ?? 0;
    const vx = fieldVector.values[valueOffset] ?? 0;
    const vy = fieldVector.values[valueOffset + 1] ?? 0;
    const vz = fieldVector.values[valueOffset + 2] ?? 0;
    const length = Math.hypot(vx, vy, vz);
    if (length === 0) continue; // skip zero-magnitude nodes (no visible vector)
    const target = visibleVectorCount * VECTOR_SEGMENT_STRIDE;
    const ux = vx / length;
    const uy = vy / length;
    const uz = vz / length;
    const halfScale = effectiveScale / 2;
    const [ax, ay, az] = offsetVectorAnchor(
      x,
      y,
      z,
      sample.pointIndex,
      surfaceNormals,
      surfaceOffsetDistance,
    );

    if (anchorMode === "tail") {
      segments[target] = ax;
      segments[target + 1] = ay;
      segments[target + 2] = az;
      segments[target + 3] = ax + ux * effectiveScale;
      segments[target + 4] = ay + uy * effectiveScale;
      segments[target + 5] = az + uz * effectiveScale;
    } else {
      segments[target] = ax - ux * halfScale;
      segments[target + 1] = ay - uy * halfScale;
      segments[target + 2] = az - uz * halfScale;
      segments[target + 3] = ax + ux * halfScale;
      segments[target + 4] = ay + uy * halfScale;
      segments[target + 5] = az + uz * halfScale;
    }
    segments[target + 6] = length / scaleMag; // relative magnitude [0..1]
    nodeIndices[visibleVectorCount] = sample.pointIndex;
    valueIndices[visibleVectorCount] = sample.valuePointIndex;
    visibleVectorCount += 1;
  }

  return visibleVectorCount > 0
    ? { segments: segments.slice(0, visibleVectorCount * VECTOR_SEGMENT_STRIDE),
        nodeIndices: nodeIndices.slice(0, visibleVectorCount),
        valueIndices: valueIndices.slice(0, visibleVectorCount) }
    : null;
}

function cachedAveragedSurfaceNodeNormals(
  topology: Viewport3DPositionSource,
  triangleIndices: ArrayLike<number> | null | undefined,
): Float32Array | null {
  if (!triangleIndices || triangleIndices.length < 3) return null;
  if (typeof triangleIndices !== "object") {
    return buildAveragedSurfaceNodeNormals(topology, triangleIndices);
  }

  let normalCache = surfaceNodeNormalCache.get(topology);
  if (!normalCache) {
    normalCache = new WeakMap<object, Float32Array | null>();
    surfaceNodeNormalCache.set(topology, normalCache);
  }

  const cacheKey = triangleIndices;
  if (normalCache.has(cacheKey)) {
    return normalCache.get(cacheKey) ?? null;
  }

  const normals = buildAveragedSurfaceNodeNormals(topology, triangleIndices);
  normalCache.set(cacheKey, normals);
  return normals;
}

export function buildAveragedSurfaceNodeNormals(
  topology: Viewport3DPositionSource,
  triangleIndices: ArrayLike<number> | null | undefined,
): Float32Array | null {
  if (!triangleIndices || triangleIndices.length < 3) return null;

  const normals = new Float32Array(topology.nodeCount * 3);
  for (let index = 0; index + 2 < triangleIndices.length; index += 3) {
    const a = triangleIndices[index] ?? 0;
    const b = triangleIndices[index + 1] ?? 0;
    const c = triangleIndices[index + 2] ?? 0;
    if (
      a >= topology.nodeCount ||
      b >= topology.nodeCount ||
      c >= topology.nodeCount
    ) {
      continue;
    }

    const ao = a * 3;
    const bo = b * 3;
    const co = c * 3;
    const ax = topology.positions[ao] ?? 0;
    const ay = topology.positions[ao + 1] ?? 0;
    const az = topology.positions[ao + 2] ?? 0;
    const abx = (topology.positions[bo] ?? 0) - ax;
    const aby = (topology.positions[bo + 1] ?? 0) - ay;
    const abz = (topology.positions[bo + 2] ?? 0) - az;
    const acx = (topology.positions[co] ?? 0) - ax;
    const acy = (topology.positions[co + 1] ?? 0) - ay;
    const acz = (topology.positions[co + 2] ?? 0) - az;
    const nx = aby * acz - abz * acy;
    const ny = abz * acx - abx * acz;
    const nz = abx * acy - aby * acx;
    const length = Math.hypot(nx, ny, nz);
    if (length <= 0) continue;

    const ux = nx / length;
    const uy = ny / length;
    const uz = nz / length;
    for (const point of [a, b, c]) {
      const offset = point * 3;
      normals[offset] += ux;
      normals[offset + 1] += uy;
      normals[offset + 2] += uz;
    }
  }

  let hasNormal = false;
  for (let point = 0; point < topology.nodeCount; point += 1) {
    const offset = point * 3;
    const nx = normals[offset] ?? 0;
    const ny = normals[offset + 1] ?? 0;
    const nz = normals[offset + 2] ?? 0;
    const length = Math.hypot(nx, ny, nz);
    if (length <= 0) continue;
    normals[offset] = nx / length;
    normals[offset + 1] = ny / length;
    normals[offset + 2] = nz / length;
    hasNormal = true;
  }

  return hasNormal ? normals : null;
}

function offsetVectorAnchor(
  x: number,
  y: number,
  z: number,
  pointIndex: number,
  surfaceNormals: Float32Array | null,
  surfaceOffsetDistance: number,
): [number, number, number] {
  if (!surfaceNormals || surfaceOffsetDistance <= 0) {
    return [x, y, z];
  }

  const offset = pointIndex * 3;
  return [
    x + (surfaceNormals[offset] ?? 0) * surfaceOffsetDistance,
    y + (surfaceNormals[offset + 1] ?? 0) * surfaceOffsetDistance,
    z + (surfaceNormals[offset + 2] ?? 0) * surfaceOffsetDistance,
  ];
}

export function resolveVectorSurfaceOffsetDistance(
  effectiveScale: number,
  anchorMode: Viewport3DVectorAnchorMode,
  surfaceOffsetEnabled: boolean,
  extraSurfaceOffsetScale: number,
): number {
  if (!surfaceOffsetEnabled) return 0;
  const baseClearance =
    anchorMode === "tail" ? effectiveScale : effectiveScale / 2;
  return baseClearance + effectiveScale * Math.max(extraSurfaceOffsetScale, 0);
}

function boundsFromMinMax(
  min: [number, number, number],
  max: [number, number, number],
): Viewport3DBounds {
  const size: [number, number, number] = [
    Math.max(max[0] - min[0], 0),
    Math.max(max[1] - min[1], 0),
    Math.max(max[2] - min[2], 0),
  ];
  const radius = Math.max(Math.hypot(size[0], size[1], size[2]) / 2, 1e-12);

  return {
    center: [
      min[0] + size[0] / 2,
      min[1] + size[1] / 2,
      min[2] + size[2] / 2,
    ],
    radius,
    size,
  };
}

function boundsFromOptionalMinMax(
  min: readonly number[] | null | undefined,
  max: readonly number[] | null | undefined,
): Viewport3DBounds | null {
  if (!min || !max || min.length < 3 || max.length < 3) {
    return null;
  }

  return boundsFromMinMax(
    [min[0] ?? 0, min[1] ?? 0, min[2] ?? 0],
    [max[0] ?? 0, max[1] ?? 0, max[2] ?? 0],
  );
}

function boundsFromUniverseConfig(value: unknown): Viewport3DBounds | null {
  const record = asRecord(value);
  if (!record) return null;

  const explicitBounds = boundsFromOptionalMinMax(
    asVec3(record.bounds_min) ?? asVec3(record.min),
    asVec3(record.bounds_max) ?? asVec3(record.max),
  );
  if (explicitBounds) return explicitBounds;

  const size = asVec3(record.size);
  if (!size) return null;

  const center = asVec3(record.center) ?? [0, 0, 0];
  const half: [number, number, number] = [
    size[0] / 2,
    size[1] / 2,
    size[2] / 2,
  ];

  return boundsFromMinMax(
    [
      center[0] - half[0],
      center[1] - half[1],
      center[2] - half[2],
    ],
    [
      center[0] + half[0],
      center[1] + half[1],
      center[2] + half[2],
    ],
  );
}

function asRecord(value: unknown): Record<string, unknown> | null {
  return Boolean(value) && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function asVec3(value: unknown): [number, number, number] | null {
  if (
    Array.isArray(value) &&
    value.length >= 3 &&
    value.slice(0, 3).every((entry) =>
      typeof entry === "number" && Number.isFinite(entry),
    )
  ) {
    return [value[0], value[1], value[2]];
  }
  return null;
}

export function resolveNodeSelectionCount(
  selection: Viewport3DNodeSelection | null | undefined,
  topology: Pick<Viewport3DPositionSource, "nodeCount">,
): number {
  const explicitIndices = selection?.nodeIndices ?? selection?.node_indices;
  if (explicitIndices !== undefined) {
    return explicitIndices.length;
  }

  const start = Math.max(
    0,
    Math.floor(selection?.nodeStart ?? selection?.node_start ?? 0),
  );
  if (start >= topology.nodeCount) {
    return 0;
  }

  const rawCount = selection?.nodeCount ?? selection?.node_count;
  const count =
    rawCount === undefined || (rawCount <= 0 && start > 0)
      ? topology.nodeCount - start
      : Math.max(0, Math.floor(rawCount));
  return Math.min(count, topology.nodeCount - start);
}

export function resolveNodeSelectionIndex(
  selection: Viewport3DNodeSelection | null | undefined,
  offset: number,
): number | null {
  const explicitIndices = selection?.nodeIndices ?? selection?.node_indices;
  if (explicitIndices !== undefined) {
    return explicitIndices[offset] ?? null;
  }

  return (selection?.nodeStart ?? selection?.node_start ?? 0) + offset;
}

function resolveNodeSelectionBoundsSize(
  selection: Viewport3DNodeSelection | null | undefined,
  topology: Pick<Viewport3DPositionSource, "nodeCount" | "positions">,
): [number, number, number] {
  const min: [number, number, number] = [Infinity, Infinity, Infinity];
  const max: [number, number, number] = [-Infinity, -Infinity, -Infinity];
  const selectedNodeCount = resolveNodeSelectionCount(selection, topology);
  for (let offset = 0; offset < selectedNodeCount; offset += 1) {
    const nodeIndex = resolveNodeSelectionIndex(selection, offset);
    if (
      nodeIndex === null ||
      !Number.isInteger(nodeIndex) ||
      nodeIndex < 0 ||
      nodeIndex >= topology.nodeCount
    ) {
      continue;
    }
    const positionOffset = nodeIndex * 3;
    for (let axis = 0; axis < 3; axis += 1) {
      const value = topology.positions[positionOffset + axis];
      if (typeof value !== "number" || !Number.isFinite(value)) continue;
      min[axis] = Math.min(min[axis], value);
      max[axis] = Math.max(max[axis], value);
    }
  }
  return min.map((value, axis) =>
    Number.isFinite(value) && Number.isFinite(max[axis])
      ? Math.max(0, max[axis] - value)
      : 0,
  ) as [number, number, number];
}

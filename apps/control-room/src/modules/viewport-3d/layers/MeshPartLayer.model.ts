import type { VisualizationTargetSettings } from "@/kernel/visualization/ObjectVisualizationController";
import type { Viewport3DFieldRenderModel, Viewport3DNodeSelection, Viewport3DTopologyPartRenderModel } from "../viewport3dRenderModel";
import { type Viewport3DMeshPart } from "../viewport3dDomainAdapter";
import type { Viewport3DRenderAdoptionIdentity, Viewport3DRenderAdoptionRegistry } from "../model/viewport3DRenderAdoptionRegistry";
import type { SessionResourceIdentity } from "@/kernel/resources/sessionResourceIdentity";
import { resolveViewport3DScalarColorBufferKey, type ScalarColorBuffer } from "../viewport3dFieldMapping";
import { type Viewport3DTargetRenderPlan } from "./viewport3DTargetRenderPlan";
import { RENDER_POLICIES, surfaceMaterialPolicyProps, surfaceMaterialPolicyPropsFront } from "./viewport3DRenderPolicy";
import type { Viewport3DMaterialProfile } from "./viewport3DMaterialProfile";
import type { Viewport3DResourceTracker } from "../viewport3dDiagnostics";
import { canApplyScalarShaderColorBuffer, createScalarSurfaceShaderMaterial, type Viewport3DScalarSurfaceMaterial } from "../viewport3dScalarSurfaceShader";
import { type Viewport3DScalarColorUploadResult } from "../hooks/useViewport3DScalarColorUpload";
import { canApplyVertexScalarColorBuffer } from "../viewport3dGeometryColors";
import { sameRenderableFieldQuantityId } from "@/kernel/api/quantityIds";
import type { MeshElementFamily } from "@/kernel/selection/selectionTypes";
import { BufferAttribute, BufferGeometry } from "three";
import { attachViewport3DSharedTopologyPosition } from "../viewport3dSharedTopologyPositions";
import { resolveViewport3DTargetSurfaceLayerInput, resolveViewport3DTargetVectorLayerInput } from "./viewport3DLayerPassInputs";

export const MESH_PART_SURFACE_USER_DATA = {
  viewportMeshPartSurface: true,
} as const;

export function resolveMeshPartScalarColors({
  fieldModel,
  partId,
  scalarColorMode,
  settings,
}: {
  fieldModel: (
    Pick<
      Viewport3DFieldRenderModel,
      "scalarColorsByMode" | "scalarColorsByPartAndMode"
    > &
      Partial<Pick<Viewport3DFieldRenderModel, "targetPasses">>
  ) | null;
  partId: string;
  scalarColorMode: string | null;
  settings: Pick<
    VisualizationTargetSettings,
    "activeQuantityId" | "scalarColorPalette"
  > &
    Partial<Pick<VisualizationTargetSettings, "surfaceProjectionMode">>;
}): ScalarColorBuffer | null {
  if (!fieldModel || !scalarColorMode) return null;
  const { scalarColors } = resolveViewport3DTargetSurfaceLayerInput({
    fieldModel,
    partId,
    scalarColorMode,
  });
  return scalarColorBufferMatchesSettings(
    scalarColors,
    scalarColorMode,
    settings,
  )
    ? scalarColors
    : null;
}

export function resolveMeshPartVectorLayerInput({
  fieldModel,
  partId,
}: Parameters<typeof resolveViewport3DTargetVectorLayerInput>[0]) {
  return resolveViewport3DTargetVectorLayerInput({ fieldModel, partId });
}

export interface MechanicalDisplacementCarrier {
  quantityId: string;
  nComp: number;
  pointCount: number;
  values: ArrayLike<number>;
  indexing?: string;
  nodeIndices?: readonly number[] | Uint32Array | null;
  revision?: string | number | null;
}

const displacementBufferIdentityIds = new WeakMap<object, number>();
let nextDisplacementBufferIdentityId = 1;

function objectIdentityToken(value: object | null | undefined): number {
  if (!value) return 0;
  let id = displacementBufferIdentityIds.get(value);
  if (id === undefined) {
    id = nextDisplacementBufferIdentityId;
    nextDisplacementBufferIdentityId += 1;
    displacementBufferIdentityIds.set(value, id);
  }
  return id;
}

/**
 * Stable, value-sensitive revision token for a mechanical displacement field.
 * Advances whenever a new typed array is received from live time evolution or
 * when sampled values mutate in place, even when `pointCount` and `warpScale`
 * remain unchanged.
 */
export function resolveMechanicalDisplacementRevisionToken(
  displacementField: MechanicalDisplacementCarrier | null | undefined,
): string {
  if (!displacementField) return "none";
  const values = displacementField.values;
  const bufId = objectIdentityToken(
    typeof values === "object" && values !== null ? (values as object) : null,
  );
  const idxId = objectIdentityToken(
    displacementField.nodeIndices && typeof displacementField.nodeIndices === "object"
      ? (displacementField.nodeIndices as object)
      : null,
  );
  const len = values.length;
  let sig = `${len}`;
  if (len > 0) {
    const probes = Math.min(8, len);
    const parts: string[] = [];
    for (let i = 0; i < probes; i += 1) {
      const sampleIndex =
        probes === 1 ? 0 : Math.floor((i * (len - 1)) / (probes - 1));
      const v = values[sampleIndex] ?? 0;
      parts.push(Number.isFinite(v) ? v.toExponential(4) : "nan");
    }
    sig = `${len}:${parts.join(",")}`;
  }
  const rev = displacementField.revision != null ? `:r=${displacementField.revision}` : "";
  return `b${bufId}:i${idxId}:n${displacementField.pointCount}${rev}:s=${sig}`;
}

/**
 * Apply scaled vertex displacement warp `x' = x + warpScale * u` strictly on
 * mechanical vertices (`Omega_mech`). Airbox parts are returned unmodified so
 * air vertices are never distorted.
 */
export function applyMechanicalDisplacementWarp({
  basePositions,
  displacementField,
  warpScale,
  isAirboxPart = false,
}: {
  basePositions: Float32Array;
  displacementField: MechanicalDisplacementCarrier | null | undefined;
  warpScale: number;
  isAirboxPart?: boolean;
}): Float32Array {
  if (
    isAirboxPart ||
    !Number.isFinite(warpScale) ||
    warpScale <= 0 ||
    !displacementField ||
    displacementField.nComp !== 3 ||
    displacementField.pointCount <= 0 ||
    displacementField.values.length < displacementField.pointCount * 3
  ) {
    return basePositions;
  }
  const nodeCount = Math.floor(basePositions.length / 3);
  if (nodeCount <= 0) return basePositions;

  const warped = new Float32Array(basePositions);
  const { nodeIndices, pointCount, values } = displacementField;
  if (nodeIndices && nodeIndices.length === pointCount) {
    for (let local = 0; local < pointCount; local += 1) {
      const globalIdx = nodeIndices[local];
      if (globalIdx === undefined || globalIdx < 0 || globalIdx >= nodeCount) {
        continue;
      }
      const uOff = local * 3;
      const pOff = globalIdx * 3;
      const ux = values[uOff] ?? 0;
      const uy = values[uOff + 1] ?? 0;
      const uz = values[uOff + 2] ?? 0;
      if (Number.isFinite(ux) && Number.isFinite(uy) && Number.isFinite(uz)) {
        warped[pOff] = (warped[pOff] ?? 0) + warpScale * ux;
        warped[pOff + 1] = (warped[pOff + 1] ?? 0) + warpScale * uy;
        warped[pOff + 2] = (warped[pOff + 2] ?? 0) + warpScale * uz;
      }
    }
    return warped;
  }

  const limit = Math.min(pointCount, nodeCount);
  for (let idx = 0; idx < limit; idx += 1) {
    const off = idx * 3;
    const ux = values[off] ?? 0;
    const uy = values[off + 1] ?? 0;
    const uz = values[off + 2] ?? 0;
    if (Number.isFinite(ux) && Number.isFinite(uy) && Number.isFinite(uz)) {
      warped[off] = (warped[off] ?? 0) + warpScale * ux;
      warped[off + 1] = (warped[off + 1] ?? 0) + warpScale * uy;
      warped[off + 2] = (warped[off + 2] ?? 0) + warpScale * uz;
    }
  }
  return warped;
}

export function createMeshPartSurfaceGeometry({
  expandSurfaceFaces,
  positions,
  surfaceIndices,
}: {
  expandSurfaceFaces: boolean;
  positions: Float32Array;
  surfaceIndices: Uint32Array | null;
}): BufferGeometry | null {
  if (!surfaceIndices?.length) return null;
  const next = new BufferGeometry();
  if (!expandSurfaceFaces) {
    attachViewport3DSharedTopologyPosition(next, positions);
    next.setIndex(new BufferAttribute(surfaceIndices, 1));
    return next;
  }

  const expandedPositions = new Float32Array(surfaceIndices.length * 3);
  for (let index = 0; index < surfaceIndices.length; index += 1) {
    const sourceNode = surfaceIndices[index] ?? -1;
    const sourceOffset = sourceNode * 3;
    const targetOffset = index * 3;
    if (sourceNode < 0 || sourceOffset + 2 >= positions.length) {
      return null;
    }
    expandedPositions[targetOffset] = positions[sourceOffset] ?? 0;
    expandedPositions[targetOffset + 1] = positions[sourceOffset + 1] ?? 0;
    expandedPositions[targetOffset + 2] = positions[sourceOffset + 2] ?? 0;
  }
  next.setAttribute("position", new BufferAttribute(expandedPositions, 3));
  return next;
}

export function resolveMeshPartBoundaryFaceIndexForPick({
  expandedSurfaceFaces,
  faceIndex,
  part,
  surfaceTriangleFacetIndices,
}: {
  expandedSurfaceFaces: boolean;
  faceIndex: number | null | undefined;
  part: Pick<
    Viewport3DMeshPart,
    "boundary_face_count" | "boundary_face_indices" | "boundary_face_start"
  >;
  surfaceTriangleFacetIndices?: Uint32Array | null;
}): number | null {
  if (faceIndex === null || faceIndex === undefined || faceIndex < 0) {
    return null;
  }
  if (
    !expandedSurfaceFaces &&
    part.boundary_face_count <= 0 &&
    !part.boundary_face_indices?.length
  ) {
    return null;
  }
  const localFaceIndex = Math.floor(faceIndex);
  const mappedFacetIndex = surfaceTriangleFacetIndices?.[localFaceIndex];
  if (expandedSurfaceFaces) return mappedFacetIndex ?? null;
  if (mappedFacetIndex !== undefined) return mappedFacetIndex;
  const explicitFaceIndex = part.boundary_face_indices?.[localFaceIndex];
  if (explicitFaceIndex !== undefined) return explicitFaceIndex;
  if (localFaceIndex >= part.boundary_face_count) return null;
  return part.boundary_face_start + localFaceIndex;
}

export function resolveMeshPartSurfacePickIdentity({
  expandedSurfaceFaces,
  faceIndex,
  part,
  surfaceHit,
  surfaceTriangleCellTypes,
  surfaceTriangleFacetIndices,
  surfaceTriangleGlobalCellOrdinals,
}: {
  expandedSurfaceFaces: boolean;
  faceIndex: number | null | undefined;
  part: Pick<
    Viewport3DMeshPart,
    "boundary_face_count" | "boundary_face_indices" | "boundary_face_start"
  >;
  surfaceHit: boolean;
  surfaceTriangleCellTypes?: Uint32Array | null;
  surfaceTriangleFacetIndices?: Uint32Array | null;
  surfaceTriangleGlobalCellOrdinals?: BigUint64Array | null;
}): {
  boundaryFaceIndex: number | null;
  elementFamily: MeshElementFamily | null;
  globalCellOrdinal: string | null;
} {
  if (
    !surfaceHit ||
    faceIndex === null ||
    faceIndex === undefined ||
    faceIndex < 0
  ) {
    return {
      boundaryFaceIndex: null,
      elementFamily: null,
      globalCellOrdinal: null,
    };
  }
  const localTriangleIndex = Math.floor(faceIndex);
  const hasCellTypes = surfaceTriangleCellTypes != null;
  const hasFacetIndices = surfaceTriangleFacetIndices != null;
  const hasGlobalCellOrdinals = surfaceTriangleGlobalCellOrdinals != null;
  const identityMapCount = Number(hasCellTypes) +
    Number(hasFacetIndices) +
    Number(hasGlobalCellOrdinals);
  if (identityMapCount === 0) {
    return {
      boundaryFaceIndex: resolveMeshPartBoundaryFaceIndexForPick({
        expandedSurfaceFaces,
        faceIndex: localTriangleIndex,
        part,
      }),
      elementFamily: null,
      globalCellOrdinal: null,
    };
  }
  if (
    identityMapCount !== 3 ||
    !surfaceTriangleCellTypes ||
    !surfaceTriangleFacetIndices ||
    !surfaceTriangleGlobalCellOrdinals ||
    surfaceTriangleCellTypes.length !== surfaceTriangleFacetIndices.length ||
    surfaceTriangleGlobalCellOrdinals.length !== surfaceTriangleFacetIndices.length ||
    localTriangleIndex >= surfaceTriangleFacetIndices.length
  ) {
    return {
      boundaryFaceIndex: null,
      elementFamily: null,
      globalCellOrdinal: null,
    };
  }
  const boundaryFaceIndex = resolveMeshPartBoundaryFaceIndexForPick({
    expandedSurfaceFaces,
    faceIndex: localTriangleIndex,
    part,
    surfaceTriangleFacetIndices,
  });
  const globalCellOrdinal =
    surfaceTriangleGlobalCellOrdinals?.[localTriangleIndex];
  const elementFamily = meshElementFamilyFromCellType(
    surfaceTriangleCellTypes?.[localTriangleIndex],
  );
  if (
    boundaryFaceIndex === null ||
    globalCellOrdinal === undefined ||
    !elementFamily
  ) {
    return {
      boundaryFaceIndex: null,
      elementFamily: null,
      globalCellOrdinal: null,
    };
  }
  return {
    boundaryFaceIndex,
    elementFamily,
    globalCellOrdinal: globalCellOrdinal.toString(10),
  };
}

function meshElementFamilyFromCellType(
  cellType: number | undefined,
): MeshElementFamily | null {
  switch (cellType) {
    case 1:
      return "tet4";
    case 2:
      return "prism6";
    case 3:
      return "pyramid5";
    case 4:
      return "hex8";
    default:
      return null;
  }
}

export function resolveRetainedMeshPartScalarColors({
  current,
  previous,
  scalarColorMode,
  settings,
  topologyRevision,
  vertexCount,
}: {
  current: ScalarColorBuffer | null;
  previous: ScalarColorBuffer | null;
  scalarColorMode: string | null;
  settings: Pick<
    VisualizationTargetSettings,
    "activeQuantityId" | "scalarColorPalette"
  > &
    Partial<Pick<VisualizationTargetSettings, "surfaceProjectionMode">>;
  topologyRevision?: number | string | null;
  vertexCount: number;
}): ScalarColorBuffer | null {
  if (current) return current;
  if (!scalarColorMode) return null;
  return scalarColorBufferMatchesRetainedSettings(
    previous,
    scalarColorMode,
    settings,
    topologyRevision,
    vertexCount,
  )
    ? previous
    : null;
}

export function resolveMeshPartVisibleScalarColorState({
  effectiveScalarColors,
  meshQualityColors,
  surfaceVertexCount,
  vertexColorsEnabled,
  visibleScalarColors,
}: {
  effectiveScalarColors: ScalarColorBuffer | null;
  meshQualityColors: ScalarColorBuffer | null;
  surfaceVertexCount: number;
  vertexColorsEnabled: boolean;
  visibleScalarColors:
    | Viewport3DScalarColorUploadResult
    | ScalarColorBuffer
    | null
    | undefined;
}): {
  canUseVertexScalarColors: boolean;
  hasScalarColors: boolean;
} {
  const actualBuffer =
    visibleScalarColors && typeof visibleScalarColors === "object" && "buffer" in visibleScalarColors
      ? visibleScalarColors.buffer
      : (visibleScalarColors ?? null);
  const visibleOrPendingColors = actualBuffer ?? effectiveScalarColors;
  const canUseVertexScalarColors =
    Boolean(meshQualityColors) ||
    (vertexColorsEnabled &&
      canApplyVertexScalarColorBuffer(
        visibleOrPendingColors,
        surfaceVertexCount,
      ));
  return {
    canUseVertexScalarColors,
    hasScalarColors: Boolean(canUseVertexScalarColors && actualBuffer),
  };
}

function scalarColorBufferMatchesSettings(
  buffer: ScalarColorBuffer | null,
  scalarColorMode: string,
  settings: Pick<
    VisualizationTargetSettings,
    "activeQuantityId" | "scalarColorPalette"
  > &
    Partial<Pick<VisualizationTargetSettings, "surfaceProjectionMode">>,
): buffer is ScalarColorBuffer {
  if (!buffer) return false;
  if (buffer.colorMode && buffer.colorMode !== scalarColorMode) return false;
  if (
    buffer.colorPalette &&
    settings.scalarColorPalette &&
    buffer.colorPalette !== settings.scalarColorPalette
  ) {
    return false;
  }
  if (
    buffer.quantityId &&
    !sameRenderableFieldQuantityId(buffer.quantityId, settings.activeQuantityId)
  ) {
    return false;
  }
  if (
    buffer.projectionMode &&
    settings.surfaceProjectionMode &&
    buffer.projectionMode !== settings.surfaceProjectionMode
  ) {
    return false;
  }
  return true;
}

export function scalarColorBufferMatchesRetainedSettings(
  buffer: ScalarColorBuffer | null,
  scalarColorMode: string,
  settings: Pick<
    VisualizationTargetSettings,
    "activeQuantityId" | "scalarColorPalette"
  > &
    Partial<Pick<VisualizationTargetSettings, "surfaceProjectionMode">>,
  topologyRevision: number | string | null | undefined,
  vertexCount: number,
): buffer is ScalarColorBuffer {
  if (!buffer) return false;
  if (buffer.colorMode && buffer.colorMode !== scalarColorMode) return false;
  if (
    buffer.colorPalette &&
    settings.scalarColorPalette &&
    buffer.colorPalette !== settings.scalarColorPalette
  ) {
    return false;
  }
  if (
    buffer.quantityId &&
    !sameRenderableFieldQuantityId(buffer.quantityId, settings.activeQuantityId)
  ) {
    return false;
  }
  if (
    buffer.topologyRevision &&
    topologyRevision !== undefined &&
    topologyRevision !== null &&
    buffer.topologyRevision !== String(topologyRevision)
  ) {
    return false;
  }
  if (
    buffer.projectionMode &&
    settings.surfaceProjectionMode &&
    buffer.projectionMode !== settings.surfaceProjectionMode
  ) {
    return false;
  }
  return (
    canApplyVertexScalarColorBuffer(buffer, vertexCount) ||
    canApplyScalarShaderColorBuffer(buffer, vertexCount)
  );
}

export function resolveMeshPartSurfacePassPolicies(surfaceOpacity: number): {
  back: ReturnType<typeof surfaceMaterialPolicyProps>;
  front: ReturnType<typeof surfaceMaterialPolicyPropsFront>;
  renderOrderBack: number;
  renderOrderFront: number | null;
} {
  const back = surfaceMaterialPolicyProps(surfaceOpacity);
  const front = surfaceMaterialPolicyPropsFront(surfaceOpacity);
  return {
    back,
    front,
    renderOrderBack: back.transparent
      ? RENDER_POLICIES.contextSurface.renderOrder
      : RENDER_POLICIES.solidSurface.renderOrder,
    renderOrderFront: front
      ? RENDER_POLICIES.contextSurfaceFront.renderOrder
      : null,
  };
}

export function createMeshPartScalarShaderMaterials({
  buffer,
  enabled,
  materialProfile,
  surfaceOpacity = 1,
  surfacePolicy = RENDER_POLICIES.solidSurface,
  surfacePolicyFront = RENDER_POLICIES.contextSurfaceFront,
  tracker,
}: {
  buffer: ScalarColorBuffer | null | undefined;
  enabled: boolean;
  materialProfile: Pick<Viewport3DMaterialProfile["magneticSurface"], "toneMapped" | "shadeStrength"> &
    Partial<Pick<Viewport3DMaterialProfile["magneticSurface"], "presentation">>;
  surfaceOpacity?: number;
  surfacePolicy?: ReturnType<typeof surfaceMaterialPolicyProps>;
  surfacePolicyFront?: ReturnType<typeof surfaceMaterialPolicyPropsFront> | null;
  tracker: Pick<Viewport3DResourceTracker, "track" | "release">;
}): {
  back: Viewport3DScalarSurfaceMaterial | null;
  front: Viewport3DScalarSurfaceMaterial | null;
} {
  if (!enabled || !buffer) {
    return { back: null, front: null };
  }
  const back = tracker.track(
    "material",
    createScalarSurfaceShaderMaterial(buffer, {
      ...surfacePolicy,
      opacity: surfaceOpacity,
      shadeStrength: materialProfile.shadeStrength,
      toneMapped: materialProfile.toneMapped,
      presentation: materialProfile.presentation,
    }),
  );
  const front = surfacePolicyFront
    ? tracker.track(
        "material",
        createScalarSurfaceShaderMaterial(buffer, {
          ...surfacePolicyFront,
          opacity: surfaceOpacity,
          shadeStrength: materialProfile.shadeStrength,
          toneMapped: materialProfile.toneMapped,
          presentation: materialProfile.presentation,
        }),
      )
    : null;
  return { back, front };
}

/** The handoff and actual layer render must agree on visible, realized content. */
export function hasMeshPartRenderableLayer({
  renderPlan, surfaceReady, wireframeReady, pointsReady, vectorsReady,
  modalSurfaceActive = false, modalVectorsActive = false,
}: {
  renderPlan: Viewport3DTargetRenderPlan;
  surfaceReady: boolean;
  wireframeReady: boolean;
  pointsReady: boolean;
  vectorsReady: boolean;
  modalSurfaceActive?: boolean;
  modalVectorsActive?: boolean;
}): boolean {
  return ((modalSurfaceActive || renderPlan.surface.visible) && surfaceReady) ||
    (renderPlan.wireframe.visible && wireframeReady) ||
    (renderPlan.points.visible && pointsReady) || renderPlan.bounds.visible ||
    ((modalVectorsActive || renderPlan.vectors.visible) && vectorsReady);
}

export function resolveMeshPartPointNodeSelection(
  geometryScope: "full" | "surface",
  partModel: Viewport3DTopologyPartRenderModel<Viewport3DMeshPart>,
): Viewport3DNodeSelection {
  return geometryScope === "full"
    ? partModel.fullNodeSelection
    : partModel.surfaceNodeSelection ?? { nodeIndices: [] };
}

export function recordMeshPartSurfaceAdoption({
  carrierId,
  fieldBufferId,
  ownerId,
  registry,
  sessionIdentity,
  scalarBuffer,
}: {
  carrierId: string;
  fieldBufferId: string | null;
  ownerId?: string;
  registry: Viewport3DRenderAdoptionRegistry;
  sessionIdentity?: SessionResourceIdentity | null;
  scalarBuffer: ScalarColorBuffer;
}): Viewport3DRenderAdoptionIdentity {
  const adoption = {
    carrierId,
    fieldBufferId: scalarBuffer.sourceFieldBufferId ?? fieldBufferId,
    kind: "surface" as const,
    resourceKey: scalarBuffer.sourceResourceKey ?? null,
    scalarBufferKey: resolveViewport3DScalarColorBufferKey(scalarBuffer),
    vectorBuildKey: null,
  };
  registry.recordSurfaceAdoption({
    byteLength:
      scalarBuffer.colors.byteLength +
      (scalarBuffer.scalarValues?.byteLength ?? 0),
    ownerId,
    ...adoption,
    sessionIdentity,
  });
  return adoption;
}

export function resolveMeshPartWireframeEdgeIndices(
  geometryScope: VisualizationTargetSettings["geometryScope"],
  partModel: Pick<
    Viewport3DTopologyPartRenderModel<Viewport3DMeshPart>,
    "edgeIndices" | "volumeEdgeIndices"
  >,
  wireframeVisible = true,
): Uint32Array | null {
  if (!wireframeVisible) return null;
  if (geometryScope === "full") {
    return partModel.volumeEdgeIndices;
  }

  return partModel.edgeIndices;
}

function canonicalTriangleKey(a: number, b: number, c: number): string {
  let lo = a;
  let mid = b;
  let hi = c;
  if (lo > mid) {
    const tmp = lo;
    lo = mid;
    mid = tmp;
  }
  if (mid > hi) {
    const tmp = mid;
    mid = hi;
    hi = tmp;
  }
  if (lo > mid) {
    const tmp = lo;
    lo = mid;
    mid = tmp;
  }
  return `${lo}:${mid}:${hi}`;
}

function resolveFemInterfaceSpatialInvQuantStep(
  positions: Float32Array | Float64Array | null | undefined,
): number | null {
  if (!positions || positions.length < 3) return null;
  let minX = Infinity;
  let maxX = -Infinity;
  let minY = Infinity;
  let maxY = -Infinity;
  let minZ = Infinity;
  let maxZ = -Infinity;
  for (let i = 0; i + 2 < positions.length; i += 3) {
    const x = positions[i]!;
    const y = positions[i + 1]!;
    const z = positions[i + 2]!;
    if (!Number.isFinite(x) || !Number.isFinite(y) || !Number.isFinite(z)) continue;
    if (x < minX) minX = x;
    if (x > maxX) maxX = x;
    if (y < minY) minY = y;
    if (y > maxY) maxY = y;
    if (z < minZ) minZ = z;
    if (z > maxZ) maxZ = z;
  }
  if (!Number.isFinite(minX)) return null;
  const span = Math.max(maxX - minX, maxY - minY, maxZ - minZ);
  const quantStep = Math.max(span * 1e-5, 1e-14);
  return 1 / quantStep;
}

function canonicalSpatialTriangleKey(
  a: number,
  b: number,
  c: number,
  positions: Float32Array | Float64Array,
  invQuantStep: number,
): string | null {
  const ia = a * 3;
  const ib = b * 3;
  const ic = c * 3;
  if (
    ia + 2 >= positions.length ||
    ib + 2 >= positions.length ||
    ic + 2 >= positions.length
  ) {
    return null;
  }
  const va = `${Math.round(positions[ia]! * invQuantStep)},${Math.round(positions[ia + 1]! * invQuantStep)},${Math.round(positions[ia + 2]! * invQuantStep)}`;
  const vb = `${Math.round(positions[ib]! * invQuantStep)},${Math.round(positions[ib + 1]! * invQuantStep)},${Math.round(positions[ib + 2]! * invQuantStep)}`;
  const vc = `${Math.round(positions[ic]! * invQuantStep)},${Math.round(positions[ic + 1]! * invQuantStep)},${Math.round(positions[ic + 2]! * invQuantStep)}`;
  if (va === vb || vb === vc || vc === va) return null;
  let lo = va;
  let mid = vb;
  let hi = vc;
  if (lo > mid) {
    const tmp = lo;
    lo = mid;
    mid = tmp;
  }
  if (mid > hi) {
    const tmp = mid;
    mid = hi;
    hi = tmp;
  }
  if (lo > mid) {
    const tmp = lo;
    lo = mid;
    mid = tmp;
  }
  return `p:${lo}|${mid}|${hi}`;
}

export interface SharedFemInterfaceFaceKeys {
  /** Coplanar interface triangles shared by 2+ visible opaque magnetic parts (strictly internal when uncut/scene-capped). */
  readonly opaqueToOpaque: ReadonlySet<string>;
  /** All triangles rendered by at least one visible opaque magnetic part (for suppressing transparent coplanar overlaps). */
  readonly opaqueSurfaceFaces: ReadonlySet<string>;
  /**
   * Per-part subset of `opaqueToOpaque` that excludes the primary owner of each
   * shared face, so exposed/peeled bilayers render each interface triangle once
   * without Z-fighting.
   */
  readonly secondaryOpaqueByPart: ReadonlyMap<string, ReadonlySet<string>>;
  /** Scale-adaptive inverse quantization step used for spatial triangle keys (broken-H1 / non-conformal interfaces). */
  readonly spatialInvQuantStep: number | null;
}

export function buildSharedFemInterfaceFaceKeys(
  parts: readonly {
    readonly opaque: boolean;
    readonly partId: string;
    readonly surfaceIndices: Uint32Array | null;
  }[],
  positions?: Float32Array | Float64Array | null,
): SharedFemInterfaceFaceKeys {
  const opaqueToOpaque = new Set<string>();
  const opaqueSurfaceFaces = new Set<string>();
  const secondaryOpaqueByPart = new Map<string, Set<string>>();
  const spatialInvQuantStep = resolveFemInterfaceSpatialInvQuantStep(positions);
  if (parts.length < 2) {
    return {
      opaqueSurfaceFaces,
      opaqueToOpaque,
      secondaryOpaqueByPart,
      spatialInvQuantStep,
    };
  }

  const firstOpaqueOwner = new Map<string, string>();
  const recordOpaqueKey = (key: string, partId: string) => {
    opaqueSurfaceFaces.add(key);
    const owner = firstOpaqueOwner.get(key);
    if (owner === undefined) {
      firstOpaqueOwner.set(key, partId);
    } else if (owner !== partId) {
      opaqueToOpaque.add(key);
      let partSuppressed = secondaryOpaqueByPart.get(partId);
      if (!partSuppressed) {
        partSuppressed = new Set<string>();
        secondaryOpaqueByPart.set(partId, partSuppressed);
      }
      partSuppressed.add(key);
    }
  };

  for (const part of parts) {
    if (!part.opaque || !part.surfaceIndices?.length) continue;
    const indices = part.surfaceIndices;
    for (let i = 0; i + 2 < indices.length; i += 3) {
      const a = indices[i] ?? 0;
      const b = indices[i + 1] ?? 0;
      const c = indices[i + 2] ?? 0;
      if (a === b || b === c || c === a) continue;
      recordOpaqueKey(canonicalTriangleKey(a, b, c), part.partId);
      if (positions && spatialInvQuantStep !== null) {
        const spatialKey = canonicalSpatialTriangleKey(
          a,
          b,
          c,
          positions,
          spatialInvQuantStep,
        );
        if (spatialKey) {
          recordOpaqueKey(spatialKey, part.partId);
        }
      }
    }
  }

  return {
    opaqueSurfaceFaces,
    opaqueToOpaque,
    secondaryOpaqueByPart,
    spatialInvQuantStep,
  };
}

/**
 * Replaces triangles matching `suppressedFaceKeys` with degenerate `(a, a, a)`
 * triangles so GPU rasterization discards coplanar bilayer interface overlaps
 * (both conformal shared-node and non-conformal / broken-H1 duplicated-node
 * interfaces) while preserving exact triangle count, `faceIndex` picking
 * alignment, and expanded vertex buffer sizes.
 */
export function suppressSharedFemInterfaceTriangles(
  surfaceIndices: Uint32Array,
  suppressedFaceKeys: ReadonlySet<string> | null | undefined,
  positions?: Float32Array | Float64Array | null,
  spatialInvQuantStep?: number | null,
): Uint32Array {
  if (!suppressedFaceKeys?.size || surfaceIndices.length < 3) {
    return surfaceIndices;
  }
  const invQuant =
    spatialInvQuantStep ??
    (positions ? resolveFemInterfaceSpatialInvQuantStep(positions) : null);
  let copy: Uint32Array | null = null;
  for (let i = 0; i + 2 < surfaceIndices.length; i += 3) {
    const a = surfaceIndices[i] ?? 0;
    const b = surfaceIndices[i + 1] ?? 0;
    const c = surfaceIndices[i + 2] ?? 0;
    if (a === b || b === c || c === a) continue;
    let matched = suppressedFaceKeys.has(canonicalTriangleKey(a, b, c));
    if (!matched && positions && invQuant !== null) {
      const spatialKey = canonicalSpatialTriangleKey(a, b, c, positions, invQuant);
      if (spatialKey) {
        matched = suppressedFaceKeys.has(spatialKey);
      }
    }
    if (!matched) continue;
    if (!copy) {
      copy = Uint32Array.from(surfaceIndices);
    }
    copy[i] = a;
    copy[i + 1] = a;
    copy[i + 2] = a;
  }
  return copy ?? surfaceIndices;
}

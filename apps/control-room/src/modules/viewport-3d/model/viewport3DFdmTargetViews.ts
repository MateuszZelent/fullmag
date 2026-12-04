import type { FdmRegionMembershipResource } from "@/kernel/api/apiTypes";
import {
  FMRM_INACTIVE_REGION_ID,
  type DecodedFieldVector,
} from "@/kernel/api/codecs";
import {
  canonicalVisualizationSceneObjectId,
  visualizationTargetIdForSceneObject,
} from "@/kernel/selection/selectionTypes";
import type { VisualizationTargetRef } from "@/kernel/visualization/ObjectVisualizationController";
import type { VisualizationTargetSettings } from "@/kernel/visualization/ObjectVisualizationController";

import type { FdmCuboidInstanceModel } from "../layers/fdmCuboidBuildModel";
import type { ScalarColorBuffer } from "../viewport3dFieldMapping";
import type {
  Viewport3DTargetFieldBufferSource,
  Viewport3DVectorBuildReference,
} from "../viewport3dRenderModel";

export interface Viewport3DFdmTargetView {
  cellIndices: Uint32Array;
  instanceOrdinals: Uint32Array;
  ownerTarget: VisualizationTargetRef;
  sourceModel: FdmCuboidInstanceModel;
  surfaceInstanceOrdinals: Uint32Array;
  target: VisualizationTargetRef;
}

export interface Viewport3DFdmTargetDefinition {
  numericRegionId: number | null;
  ownerTarget: VisualizationTargetRef;
  target: VisualizationTargetRef;
}

export interface Viewport3DFdmTargetDefinitionsResult {
  definitions: readonly Viewport3DFdmTargetDefinition[];
  reason: string | null;
  status: "incompatible" | "ready";
}

export interface Viewport3DFdmTargetRenderView extends Viewport3DFdmTargetView {
  fieldBuffer: Viewport3DTargetFieldBufferSource | null;
  fieldVector: DecodedFieldVector | null;
  settings: VisualizationTargetSettings;
  surfaceColors: ScalarColorBuffer | null;
  vectorColors: ScalarColorBuffer | null;
  vectorGlyphColors: ScalarColorBuffer | null;
  vectorBuildReference?: Viewport3DVectorBuildReference | null;
  vectorSegments: Float32Array | null;
}

export function buildViewport3DFdmTargetSurfaceCellIndices(
  view: Viewport3DFdmTargetView,
): Uint32Array {
  const cellIndices = new Uint32Array(view.surfaceInstanceOrdinals.length);
  for (let index = 0; index < view.surfaceInstanceOrdinals.length; index += 1) {
    const instanceOrdinal = view.surfaceInstanceOrdinals[index] ?? 0;
    cellIndices[index] = view.sourceModel.cellIndices[instanceOrdinal] ?? 0;
  }
  return cellIndices;
}

export interface Viewport3DFdmTargetViewsResult {
  reason: string | null;
  status: "incompatible" | "ready";
  views: readonly Viewport3DFdmTargetView[];
}

export interface Viewport3DFdmTargetRenderViewCacheEntry {
  baseView: Viewport3DFdmTargetView;
  fieldConsumersCompatible: boolean;
  renderKey: string;
  view: Viewport3DFdmTargetRenderView;
}

const renderViewCache = new WeakMap<
  Viewport3DFdmTargetView,
  Viewport3DFdmTargetRenderViewCacheEntry
>();
const surfaceColorCache = new WeakMap<
  object,
  { colorKey: string; colors: ScalarColorBuffer | null }
>();
const vectorGlyphColorCache = new WeakMap<
  object,
  { colorKey: string; colors: ScalarColorBuffer | null }
>();

export function memoizeViewport3DFdmSurfaceColors({
  build,
  colorKey,
  owner,
}: {
  build: () => ScalarColorBuffer | null;
  colorKey: string;
  owner: object;
}): ScalarColorBuffer | null {
  const cached = surfaceColorCache.get(owner);
  if (cached?.colorKey === colorKey) return cached.colors;
  const colors = build();
  surfaceColorCache.set(owner, { colorKey, colors });
  return colors;
}

export function memoizeViewport3DFdmVectorGlyphColors({
  build,
  colorKey,
  owner,
}: {
  build: () => ScalarColorBuffer | null;
  colorKey: string;
  owner: object;
}): ScalarColorBuffer | null {
  const cached = vectorGlyphColorCache.get(owner);
  if (cached?.colorKey === colorKey) return cached.colors;
  const colors = build();
  vectorGlyphColorCache.set(owner, { colorKey, colors });
  return colors;
}

export function memoizeViewport3DFdmTargetSurfaceColors({
  build,
  colorKey,
  view,
}: {
  build: () => ScalarColorBuffer | null;
  colorKey: string;
  view: Viewport3DFdmTargetView;
}): ScalarColorBuffer | null {
  return memoizeViewport3DFdmSurfaceColors({ build, colorKey, owner: view });
}

interface MutableTargetView {
  instanceOrdinals: number[];
  ownerTarget: VisualizationTargetRef;
  target: VisualizationTargetRef;
}

export function buildViewport3DFdmTargetViews({
  membership,
  model,
  realizedRegionIds,
  sceneObjectIds,
}: {
  membership: FdmRegionMembershipResource | null | undefined;
  model: FdmCuboidInstanceModel | null | undefined;
  realizedRegionIds: Uint32Array | null | undefined;
  /** Authored scene ids disambiguate backend magnet/geometry aliases. */
  sceneObjectIds?: ReadonlySet<string>;
}): Viewport3DFdmTargetViewsResult {
  if (!membership || !model || !realizedRegionIds) {
    return incompatible("membership-or-model-unavailable");
  }
  if (!hasCurrentMembershipFreshness(membership)) {
    return incompatible("membership-not-current");
  }
  if (
    realizedRegionIds.length !== membership.cell_count ||
    realizedRegionIds.length !==
      model.gridShape[0] * model.gridShape[1] * model.gridShape[2] ||
    membership.counts.some((count, axis) => count !== model.gridShape[axis])
  ) {
    return incompatible("membership-cell-count-mismatch");
  }

  const definitionsResult = buildViewport3DFdmTargetDefinitions(
    membership,
    sceneObjectIds,
  );
  if (definitionsResult.status !== "ready") {
    return incompatible(definitionsResult.reason ?? "invalid-region-legend");
  }

  const legendByNumericId = new Map<number, FdmRegionMembershipResource["region_legend"][number]>();
  for (const entry of membership.region_legend) {
    legendByNumericId.set(entry.numeric_id, entry);
  }
  const objectIds = resolveFdmMembershipObjectIds(membership, sceneObjectIds);
  const targetIdByNumericRegionId = new Map<number, string>();
  const ownerTargetIdByNumericRegionId = new Map<number, string>();
  for (const entry of membership.region_legend) {
    const objectId = resolveFdmMembershipObjectId(
      entry.object_id,
      sceneObjectIds,
    );
    if (!objectId) return incompatible("invalid-region-legend");
    const ownerTarget = objectTarget(objectId);
    ownerTargetIdByNumericRegionId.set(entry.numeric_id, ownerTarget.id);
    targetIdByNumericRegionId.set(
      entry.numeric_id,
      visualizationTargetIdForSceneObject(objectId, entry.region_id),
    );
  }
  // When the region legend is empty (homogeneous magnet, no sub-regions),
  // every active cell has region ID 0 ("active-unassigned") and must be
  // owned by exactly one scene object. The membership descriptor can contain
  // both a magnet id and a generated geometry alias; resolve that alias only
  // when the authored scene proves the owner. Never paint one of several
  // independent scene objects by choosing a lexical first id.
  //
  // Fallback: when sceneObjectIds are unavailable (scene not loaded yet),
  // the backend may list both "film" and "film_geom" as separate entries.
  // Canonical deduplication (strip _geom suffix) collapses these to one
  // effective owner, avoiding the ambiguous-owner error during initial load.
  const unassignedOwnerObjectId =
    objectIds.size === 1
      ? (objectIds.values().next().value as string)
      : resolveCanonicalUnassignedOwner(objectIds, membership.region_legend.length);
  const unassignedTargetId = unassignedOwnerObjectId
    ? visualizationTargetIdForSceneObject(unassignedOwnerObjectId)
    : null;
  const modelRegionIds = model.regionIds;
  if (!modelRegionIds || modelRegionIds.length !== model.count) {
    return incompatible("sampled-model-membership-unavailable");
  }
  for (const numericRegionId of realizedRegionIds) {
    if (numericRegionId === FMRM_INACTIVE_REGION_ID) continue;
    if (numericRegionId === 0) {
      if (!unassignedTargetId) {
        return incompatible("ambiguous-active-unassigned-owner");
      }
      continue;
    }
    if (!targetIdByNumericRegionId.has(numericRegionId)) {
      return incompatible("sampled-region-missing-from-legend");
    }
  }
  const viewsByTargetId = new Map<string, MutableTargetView>();
  const appendInstance = (
    target: VisualizationTargetRef,
    ownerTarget: VisualizationTargetRef,
    instanceOrdinal: number,
  ) => {
    const view = viewsByTargetId.get(target.id) ?? {
      instanceOrdinals: [],
      ownerTarget,
      target,
    };
    view.instanceOrdinals.push(instanceOrdinal);
    viewsByTargetId.set(target.id, view);
  };
  for (let instanceOrdinal = 0; instanceOrdinal < model.count; instanceOrdinal += 1) {
    const cellOrdinal = model.cellIndices[instanceOrdinal];
    const numericRegionId = modelRegionIds[instanceOrdinal];
    if (
      cellOrdinal === undefined ||
      cellOrdinal >= membership.cell_count ||
      numericRegionId === undefined ||
      realizedRegionIds[cellOrdinal] !== numericRegionId
    ) {
      return incompatible("sampled-membership-out-of-range");
    }

    let ownerTarget: VisualizationTargetRef;
    let target: VisualizationTargetRef;
    if (numericRegionId === 0) {
      if (!unassignedOwnerObjectId) {
        return incompatible("ambiguous-active-unassigned-owner");
      }
      const objectId = unassignedOwnerObjectId;
      ownerTarget = objectTarget(objectId);
      target = ownerTarget;
    } else {
      const entry = legendByNumericId.get(numericRegionId);
      if (!entry) {
        return incompatible("sampled-region-missing-from-legend");
      }
      const objectId = resolveFdmMembershipObjectId(
        entry.object_id,
        sceneObjectIds,
      );
      if (!objectId) return incompatible("invalid-region-legend");
      ownerTarget = objectTarget(objectId);
      target = {
        id: visualizationTargetIdForSceneObject(objectId, entry.region_id),
        kind: "region",
        label: entry.region_id,
      };
    }

    // The object target is the normal render carrier.  Region targets are
    // sparse overrides, so keep one shared-model aggregate per owner in
    // addition to the region view.  Only index arrays are partitioned; all
    // geometry remains owned by `model`.
    appendInstance(ownerTarget, ownerTarget, instanceOrdinal);
    if (target.id !== ownerTarget.id) {
      appendInstance(target, ownerTarget, instanceOrdinal);
    }
  }

  const views = Array.from(viewsByTargetId.values(), (view) => {
    const instanceOrdinals = Uint32Array.from(view.instanceOrdinals);
    const cellIndices = new Uint32Array(instanceOrdinals.length);
    for (let index = 0; index < instanceOrdinals.length; index += 1) {
      cellIndices[index] = model.cellIndices[instanceOrdinals[index] ?? 0] ?? 0;
    }
    const surfaceInstanceOrdinals = resolveExactTargetSurfaceInstances({
      instanceOrdinals,
      model,
      realizedRegionIds,
      // FDM target views are constructed only for object and region targets;
      // keep the narrow surface-partition contract explicit at this boundary.
      targetKind: view.target.kind === "region" ? "region" : "object",
      targetId: view.target.id,
      targetIdByNumericRegionId,
      ownerTargetIdByNumericRegionId,
      unassignedTargetId,
    });
    return {
      cellIndices,
      instanceOrdinals,
      ownerTarget: view.ownerTarget,
      sourceModel: model,
      surfaceInstanceOrdinals,
      target: view.target,
    };
  }).toSorted(compareTargetViews);

  return { reason: null, status: "ready", views };
}

export function resolveFdmConductorRegionIds(
  field: DecodedFieldVector,
  objectId: string,
  gridCellCount: number,
): Uint32Array | null {
  const { nodeIndices, pointCount } = field;
  if (
    field.scopeKind !== "object" || field.scopeId !== objectId ||
    field.indexing !== "explicit_node_indices" || !nodeIndices?.length ||
    nodeIndices.length !== pointCount || pointCount > gridCellCount
  ) return null;
  const regionIds = new Uint32Array(gridCellCount).fill(FMRM_INACTIVE_REGION_ID);
  for (const cell of nodeIndices) {
    if (!Number.isSafeInteger(cell) || cell < 0 || cell >= gridCellCount ||
        regionIds[cell] !== FMRM_INACTIVE_REGION_ID) return null;
    regionIds[cell] = 0;
  }
  return regionIds;
}

export function buildFdmConductorTargetView(
  target: VisualizationTargetRef,
  sourceModel: FdmCuboidInstanceModel,
  realizedRegionIds: Uint32Array,
): Viewport3DFdmTargetView {
  const instanceOrdinals = Uint32Array.from(sourceModel.cellIndices, (_cell, ordinal) => ordinal);
  const surfaceInstanceOrdinals = resolveExactTargetSurfaceInstances({
    instanceOrdinals,
    model: sourceModel,
    realizedRegionIds,
    targetKind: "object",
    targetId: target.id,
    targetIdByNumericRegionId: new Map(),
    ownerTargetIdByNumericRegionId: new Map(),
    unassignedTargetId: target.id,
  });
  return {
    cellIndices: sourceModel.cellIndices,
    instanceOrdinals,
    ownerTarget: target,
    sourceModel,
    surfaceInstanceOrdinals,
    target,
  };
}

export function memoizeViewport3DFdmTargetRenderView({
  build,
  fieldConsumersCompatible,
  renderKey,
  view,
}: {
  build: () => Viewport3DFdmTargetRenderView;
  fieldConsumersCompatible: boolean;
  renderKey: string;
  view: Viewport3DFdmTargetView;
}): Viewport3DFdmTargetRenderView {
  const cached = renderViewCache.get(view);
  if (
    cached?.renderKey === renderKey &&
    cached.fieldConsumersCompatible === fieldConsumersCompatible
  ) {
    return cached.view;
  }
  const built = build();
  const rendered = fieldConsumersCompatible
    ? built
    : {
        ...built,
        fieldBuffer: null,
        fieldVector: null,
        surfaceColors: null,
        vectorColors: null,
        vectorGlyphColors: null,
        vectorBuildReference: null,
        vectorSegments: null,
      };
  renderViewCache.set(view, {
    baseView: view,
    fieldConsumersCompatible,
    renderKey,
    view: rendered,
  });
  return rendered;
}

function resolveExactTargetSurfaceInstances({
  instanceOrdinals,
  model,
  realizedRegionIds,
  targetKind,
  targetId,
  ownerTargetIdByNumericRegionId,
  targetIdByNumericRegionId,
  unassignedTargetId,
}: {
  instanceOrdinals: Uint32Array;
  model: FdmCuboidInstanceModel;
  realizedRegionIds: Uint32Array;
  targetKind: "object" | "region";
  targetId: string;
  ownerTargetIdByNumericRegionId: ReadonlyMap<number, string>;
  targetIdByNumericRegionId: ReadonlyMap<number, string>;
  unassignedTargetId: string | null;
}): Uint32Array {
  const [nx, ny, nz] = model.gridShape;
  const xy = nx * ny;
  const surface = new Uint32Array(instanceOrdinals.length);
  let surfaceCount = 0;
  const targetAt = (cellIndex: number): string | null => {
    const numericRegionId = realizedRegionIds[cellIndex];
    if (
      numericRegionId === undefined ||
      numericRegionId === FMRM_INACTIVE_REGION_ID
    ) {
      return null;
    }
    if (numericRegionId === 0) return unassignedTargetId;
    return (
      (targetKind === "object"
        ? ownerTargetIdByNumericRegionId.get(numericRegionId)
        : targetIdByNumericRegionId.get(numericRegionId)) ?? null
    );
  };
  for (const sourceInstance of instanceOrdinals) {
    const cellIndex = model.cellIndices[sourceInstance];
    if (cellIndex === undefined) continue;
    const ix = cellIndex % nx;
    const iy = Math.floor(cellIndex / nx) % ny;
    const iz = Math.floor(cellIndex / xy) % nz;
    const boundary =
      ix === 0 ||
      iy === 0 ||
      iz === 0 ||
      ix === nx - 1 ||
      iy === ny - 1 ||
      iz === nz - 1 ||
      [
        cellIndex - 1,
        cellIndex + 1,
        cellIndex - nx,
        cellIndex + nx,
        cellIndex - xy,
        cellIndex + xy,
      ].some((neighbor) => targetAt(neighbor) !== targetId);
    if (!boundary) continue;
    surface[surfaceCount] = sourceInstance;
    surfaceCount += 1;
  }
  if (surfaceCount > 0) return surface.slice(0, surfaceCount);
  return instanceOrdinals.length > 0
    ? Uint32Array.of(instanceOrdinals[0] ?? 0)
    : new Uint32Array();
}

export function buildViewport3DFdmTargetDefinitions(
  membership: FdmRegionMembershipResource | null | undefined,
  sceneObjectIds?: ReadonlySet<string>,
): Viewport3DFdmTargetDefinitionsResult {
  if (!membership) {
    return { definitions: [], reason: "membership-unavailable", status: "incompatible" };
  }
  if (!hasCurrentMembershipFreshness(membership)) {
    return { definitions: [], reason: "membership-not-current", status: "incompatible" };
  }

  const definitions: Viewport3DFdmTargetDefinition[] = [];
  const seenNumericIds = new Set<number>();
  const seenTargetIds = new Set<string>();
  const objectIds = resolveFdmMembershipObjectIds(membership, sceneObjectIds);
  for (const entry of membership.region_legend) {
    const objectId = resolveFdmMembershipObjectId(
      entry.object_id,
      sceneObjectIds,
    );
    if (!objectId) {
      return { definitions: [], reason: "invalid-region-legend", status: "incompatible" };
    }
    objectIds.add(objectId);
  }
  // Canonical dedup: collapse aliases like "film"/"film_geom" into one
  // canonical ID when there is no scene disambiguation.
  const effectiveObjectIds =
    membership.region_legend.length === 0 && objectIds.size > 1
      ? new Set([...objectIds].map(canonicalVisualizationSceneObjectId))
      : objectIds;
  for (const objectId of [...effectiveObjectIds].toSorted()) {
    const target = objectTarget(objectId);
    definitions.push({ numericRegionId: null, ownerTarget: target, target });
    seenTargetIds.add(target.id);
  }
  for (const entry of membership.region_legend) {
    const objectId = resolveFdmMembershipObjectId(
      entry.object_id,
      sceneObjectIds,
    );
    if (
      !Number.isInteger(entry.numeric_id) ||
      entry.numeric_id <= 0 ||
      !objectId ||
      !entry.region_id ||
      seenNumericIds.has(entry.numeric_id)
    ) {
      return { definitions: [], reason: "invalid-region-legend", status: "incompatible" };
    }
    const ownerTarget = objectTarget(objectId);
    const target: VisualizationTargetRef = {
      id: visualizationTargetIdForSceneObject(objectId, entry.region_id),
      kind: "region",
      label: entry.region_id,
    };
    if (seenTargetIds.has(target.id)) {
      return { definitions: [], reason: "invalid-region-legend", status: "incompatible" };
    }
    seenNumericIds.add(entry.numeric_id);
    seenTargetIds.add(target.id);
    definitions.push({ numericRegionId: entry.numeric_id, ownerTarget, target });
  }
  return { definitions, reason: null, status: "ready" };
}

function incompatible(reason: string): Viewport3DFdmTargetViewsResult {
  return { reason, status: "incompatible", views: [] };
}

function hasCurrentMembershipFreshness(
  membership: FdmRegionMembershipResource,
): boolean {
  return (
    typeof membership.freshness === "string" &&
    membership.freshness.trim().toLowerCase() === "current"
  );
}

function normalizeMembershipObjectId(value: string): string | null {
  const normalized = value.trim().replace(/^object:/, "");
  return normalized || null;
}

function resolveFdmMembershipObjectIds(
  membership: FdmRegionMembershipResource,
  sceneObjectIds: ReadonlySet<string> | undefined,
): Set<string> {
  const objectIds = new Set<string>();
  for (const value of membership.object_ids ?? []) {
    const objectId = resolveFdmMembershipObjectId(value, sceneObjectIds);
    if (objectId) objectIds.add(objectId);
  }
  for (const entry of membership.region_legend) {
    const objectId = resolveFdmMembershipObjectId(
      entry.object_id,
      sceneObjectIds,
    );
    if (objectId) objectIds.add(objectId);
  }
  if (membership.region_legend.length === 0 && sceneObjectIds?.size === 1) {
    const soleSceneObjectId = [...sceneObjectIds]
      .map((sceneId) => normalizeMembershipObjectId(sceneId))
      .filter((sceneId): sceneId is string => Boolean(sceneId))
      .map(canonicalVisualizationSceneObjectId)[0];
    if (soleSceneObjectId) {
      // A homogeneous single-object scene has only one possible authored owner
      // for active-unassigned (region_id = 0) cells. When backend membership
      // omits object_ids or emits a magnet/geometry alias that differs from the
      // sole authored scene object id, bind directly to that sole scene object
      // so visualization settings and realized-object suppression align.
      return new Set([soleSceneObjectId]);
    }
  }
  return objectIds;
}

function resolveFdmMembershipObjectId(
  value: string,
  sceneObjectIds: ReadonlySet<string> | undefined,
): string | null {
  const normalized = normalizeMembershipObjectId(value);
  if (!normalized || !sceneObjectIds || sceneObjectIds.size === 0) {
    return normalized;
  }

  const sceneIds = [
    ...new Set(
      [...sceneObjectIds]
        .map((sceneId) => normalizeMembershipObjectId(sceneId))
        .filter((sceneId): sceneId is string => Boolean(sceneId))
        .map(canonicalVisualizationSceneObjectId),
    ),
  ];
  const canonical = canonicalVisualizationSceneObjectId(normalized);
  const matches = sceneIds.filter(
    (sceneId) =>
      sceneId === normalized ||
      sceneId === canonical ||
      normalized === `${sceneId}-geometry` ||
      normalized === `${sceneId}_geometry` ||
      normalized === `${sceneId}_geom`,
  );
  return matches.length === 1 ? matches[0] ?? normalized : normalized;
}

/**
 * When sceneObjectIds are unavailable, the backend may list both a magnet
 * name and its generated geometry alias (e.g. "film" and "film_geom") as
 * separate entries.  Canonical deduplication (`canonicalVisualizationSceneObjectId`)
 * strips known suffixes like `_geom`, collapsing aliases of the same physical
 * object into one canonical ID.  If after dedup exactly one canonical ID
 * remains **and** the region legend is empty (no sub-regions to disambiguate),
 * that ID is the unambiguous owner of all active-unassigned cells.
 */
function resolveCanonicalUnassignedOwner(
  objectIds: ReadonlySet<string>,
  legendLength: number,
): string | null {
  if (legendLength > 0) return null; // sub-regions require explicit legend resolution
  const canonicalIds = new Set(
    [...objectIds].map(canonicalVisualizationSceneObjectId),
  );
  return canonicalIds.size === 1
    ? (canonicalIds.values().next().value as string)
    : null;
}

function objectTarget(objectId: string): VisualizationTargetRef {
  return {
    id: visualizationTargetIdForSceneObject(objectId),
    kind: "object",
    label: objectId,
  };
}

function compareTargetViews(
  left: Viewport3DFdmTargetView,
  right: Viewport3DFdmTargetView,
): number {
  if (left.target.kind !== right.target.kind) {
    return left.target.kind === "object" ? -1 : 1;
  }
  return left.target.id.localeCompare(right.target.id);
}

function fdmVisualSettingsEquivalent(
  left: VisualizationTargetSettings,
  right: VisualizationTargetSettings,
): boolean {
  return (
    left.visible === right.visible &&
    left.shaderVisible === right.shaderVisible &&
    left.surfaceOpacityPercent === right.surfaceOpacityPercent &&
    left.surfaceColorSource === right.surfaceColorSource &&
    left.shaderColorMode === right.shaderColorMode &&
    left.shaderMonoColor === right.shaderMonoColor &&
    left.surfaceProjectionMode === right.surfaceProjectionMode &&
    left.activeQuantityId === right.activeQuantityId &&
    left.scalarColorPalette === right.scalarColorPalette &&
    left.scalarRangePolicy?.mode === right.scalarRangePolicy?.mode &&
    left.scalarRangePolicy?.min === right.scalarRangePolicy?.min &&
    left.scalarRangePolicy?.max === right.scalarRangePolicy?.max &&
    left.wireframeVisible === right.wireframeVisible &&
    left.wireframeOpacityPercent === right.wireframeOpacityPercent &&
    left.wireframeColor === right.wireframeColor &&
    left.wireframeGeometryScope === right.wireframeGeometryScope &&
    left.pointsVisible === right.pointsVisible &&
    left.pointOpacityPercent === right.pointOpacityPercent &&
    left.pointColor === right.pointColor &&
    left.vectorsVisible === right.vectorsVisible &&
    left.vectorColorMode === right.vectorColorMode &&
    left.vectorMonoColor === right.vectorMonoColor &&
    left.vectorAlphaPercent === right.vectorAlphaPercent &&
    left.vectorThickness === right.vectorThickness &&
    left.vectorBudget === right.vectorBudget &&
    left.vectorLengthScale === right.vectorLengthScale &&
    left.vectorCenteringEnabled === right.vectorCenteringEnabled &&
    left.vectorSurfaceOffsetEnabled === right.vectorSurfaceOffsetEnabled &&
    left.vectorSurfaceOffsetScale === right.vectorSurfaceOffsetScale &&
    left.boundsVisible === right.boundsVisible &&
    left.boundsOpacityPercent === right.boundsOpacityPercent &&
    left.geometryScope === right.geometryScope
  );
}

function fdmSurfaceColorsCompatible(
  regionColors: ScalarColorBuffer | null,
  ownerColors: ScalarColorBuffer | null,
): boolean {
  if (!regionColors && !ownerColors) return true;
  if (!regionColors || !ownerColors) return false;
  return (
    regionColors.quantityId === ownerColors.quantityId &&
    regionColors.colorMode === ownerColors.colorMode &&
    regionColors.colorPalette === ownerColors.colorPalette &&
    regionColors.complexRepresentation === ownerColors.complexRepresentation &&
    regionColors.complexPhaseRad === ownerColors.complexPhaseRad &&
    regionColors.amplitudeScale === ownerColors.amplitudeScale &&
    regionColors.range.min === ownerColors.range.min &&
    regionColors.range.max === ownerColors.range.max
  );
}

function filterUint32Ordinals(
  ordinals: Uint32Array,
  excluded: ReadonlySet<number>,
): { keptPositions: number[]; values: Uint32Array } {
  const kept: number[] = [];
  const keptPositions: number[] = [];
  for (let index = 0; index < ordinals.length; index += 1) {
    const ordinal = ordinals[index] ?? 0;
    if (excluded.has(ordinal)) continue;
    kept.push(ordinal);
    keptPositions.push(index);
  }
  return { keptPositions, values: Uint32Array.from(kept) };
}

function compactSurfaceColorBufferForKeptPositions(
  buffer: ScalarColorBuffer | null,
  expectedLength: number,
  keptPositions: readonly number[],
): ScalarColorBuffer | null {
  if (!buffer) return null;
  if (buffer.colors.length !== expectedLength * 3) return buffer;
  const nextColors = new Float32Array(keptPositions.length * 3);
  for (let i = 0; i < keptPositions.length; i += 1) {
    const src = (keptPositions[i] ?? 0) * 3;
    const dst = i * 3;
    nextColors[dst] = buffer.colors[src] ?? 0;
    nextColors[dst + 1] = buffer.colors[src + 1] ?? 0;
    nextColors[dst + 2] = buffer.colors[src + 2] ?? 0;
  }
  return {
    ...buffer,
    colors: nextColors,
  };
}

/**
 * Partitions FDM render views so no cell ordinal is ever drawn twice by both
 * an `object:<id>` owner carrier and its child `region:<id>:*` carriers.
 *
 * - Child regions with visual settings and color buffers identical to their
 *   visible owner are folded into the owner draw (avoiding 100% coplanar overlap).
 * - Child regions that override visibility, opacity, color, quantity, or overlays
 *   are subtracted from the owner's rendered ordinals (with owner `surfaceColors`
 *   compacted to match) and rendered independently when visible.
 */
export function partitionRenderedFdmTargetViews<
  T extends Viewport3DFdmTargetRenderView,
>(views: readonly T[]): readonly T[] {
  if (views.length <= 1) return views;

  const ownerById = new Map<string, T>();
  const regionsByOwnerId = new Map<string, T[]>();

  for (const view of views) {
    if (view.target.kind === "region") {
      const list = regionsByOwnerId.get(view.ownerTarget.id) ?? [];
      list.push(view);
      regionsByOwnerId.set(view.ownerTarget.id, list);
    } else {
      ownerById.set(view.target.id, view);
    }
  }

  if (regionsByOwnerId.size === 0) return views;

  const result: T[] = [];

  for (const view of views) {
    if (view.target.kind === "region") continue;
    const regions = regionsByOwnerId.get(view.target.id);
    if (!regions?.length) {
      result.push(view);
      continue;
    }

    const subtractedOrdinals = new Set<number>();
    const separateRegions: T[] = [];

    for (const regionView of regions) {
      const sameAsOwner =
        view.settings.visible &&
        fdmVisualSettingsEquivalent(regionView.settings, view.settings) &&
        fdmSurfaceColorsCompatible(regionView.surfaceColors, view.surfaceColors);
      if (sameAsOwner) {
        continue;
      }
      for (let i = 0; i < regionView.instanceOrdinals.length; i += 1) {
        subtractedOrdinals.add(regionView.instanceOrdinals[i] ?? 0);
      }
      if (regionView.settings.visible) {
        separateRegions.push(regionView);
      }
    }

    if (view.settings.visible) {
      if (subtractedOrdinals.size === 0) {
        result.push(view);
      } else {
        const filteredInstances = filterUint32Ordinals(
          view.instanceOrdinals,
          subtractedOrdinals,
        );
        if (filteredInstances.values.length > 0) {
          const filteredSurface = filterUint32Ordinals(
            view.surfaceInstanceOrdinals,
            subtractedOrdinals,
          );
          const filteredCellIndices = new Uint32Array(
            filteredInstances.keptPositions.length,
          );
          for (let i = 0; i < filteredInstances.keptPositions.length; i += 1) {
            filteredCellIndices[i] =
              view.cellIndices[filteredInstances.keptPositions[i] ?? 0] ?? 0;
          }
          const surfaceAligned =
            view.settings.geometryScope === "surface" &&
            view.surfaceColors?.colors.length ===
              view.surfaceInstanceOrdinals.length * 3;
          const compactedSurfaceColors = surfaceAligned
            ? compactSurfaceColorBufferForKeptPositions(
                view.surfaceColors,
                view.surfaceInstanceOrdinals.length,
                filteredSurface.keptPositions,
              )
            : compactSurfaceColorBufferForKeptPositions(
                view.surfaceColors,
                view.instanceOrdinals.length,
                filteredInstances.keptPositions,
              );
          result.push({
            ...view,
            cellIndices: filteredCellIndices,
            instanceOrdinals: filteredInstances.values,
            surfaceColors: compactedSurfaceColors,
            surfaceInstanceOrdinals: filteredSurface.values,
          });
        }
      }
    }

    for (const regionView of separateRegions) {
      result.push(regionView);
    }
  }

  // Preserve orphan region views whose owner wasn't present in `views`.
  for (const [ownerId, regions] of regionsByOwnerId.entries()) {
    if (ownerById.has(ownerId)) continue;
    for (const regionView of regions) {
      if (regionView.settings.visible) result.push(regionView);
    }
  }

  return result;
}

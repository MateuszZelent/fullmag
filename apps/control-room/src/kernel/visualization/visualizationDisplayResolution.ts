import { isVisualizationAirboxIdentity } from "@/kernel/selection/selectionTypes";

import type { VisualizationTargetSettings } from "./ObjectVisualizationController";

export type VisualizationTopologyFreshness = "current" | "stale" | "unknown";

export interface VisualizationTopologyFreshnessOptions {
  targetObjectId?: string | null;
}

export type ManifestRenderableCarrierKind =
  | "mesh-parts"
  | "mixed"
  | "object-segments"
  | "unavailable";

interface VisualizationRenderDegradation {
  code: "topology-provenance-unknown" | "topology-stale";
  message: string;
}

export interface VisualizationRenderResolution {
  degradedReasons: VisualizationRenderDegradation[];
  finalSettings: VisualizationTargetSettings;
  requestedSettings: VisualizationTargetSettings;
}

type JsonRecord = Record<string, unknown>;

export function resolveVisualizationTopologyFreshness(
  scene: unknown,
  manifest: unknown,
  options: VisualizationTopologyFreshnessOptions = {},
): VisualizationTopologyFreshness {
  const sceneRecord = asRecord(scene);
  const sceneRevision = resolveSceneRevision(scene);
  const manifestRecord = asRecord(manifest);
  const qualifiedSceneRevision = asFiniteNumber(manifestRecord?.validated_for_scene_revision) ??
    asFiniteNumber(manifestRecord?.source_scene_revision);

  if (sceneRevision === null) {
    return "unknown";
  }

  if (qualifiedSceneRevision === null) {
    const cleanTopologyCoverage =
      !sceneHasDirtyGeometry(sceneRecord) &&
      manifestCoversVisibleSceneObjects(
        sceneRecord,
        manifestRecord,
        options.targetObjectId,
      );
    if (sceneHasDirtyGeometry(sceneRecord)) {
      return "unknown";
    }
    if (!manifestRecord) {
      return sceneHasKnownObjects(sceneRecord) ? "current" : "unknown";
    }
    return cleanTopologyCoverage ? "current" : "unknown";
  }

  return sceneRevision === qualifiedSceneRevision ? "current" : "stale";
}

/**
 * SceneResource accepts both revision spellings while older live bundles may
 * still publish scene_revision. Keep all viewport consumers on one fallback.
 */
export function resolveSceneRevision(value: unknown): number | null {
  const record = asRecord(value);
  return (
    asFiniteNumber(record?.revision) ??
    asFiniteNumber(record?.scene_revision)
  );
}

export function isVisualizationTopologyCurrent(
  freshness: VisualizationTopologyFreshness,
): boolean {
  return freshness === "current";
}

export function isVisualizationTopologyRenderable(
  freshness: VisualizationTopologyFreshness,
): boolean {
  return freshness !== "unknown";
}

export function resolveTopologyConstrainedVisualizationSettings(
  settings: VisualizationTargetSettings,
): VisualizationTargetSettings {
  const staleVisible = settings.visible;
  const wireframeVisible =
    staleVisible &&
    (settings.shaderVisible ||
      settings.wireframeVisible ||
      settings.pointsVisible ||
      settings.vectorsVisible);

  return {
    ...settings,
    geometryScope: "surface",
    surfaceOpacityPercent: Math.min(settings.surfaceOpacityPercent, 35),
    pointsVisible: false,
    renderMode: "wireframe",
    shaderVisible: false,
    vectorAlphaPercent: 0,
    vectorsVisible: false,
    wireframeOpacityPercent: Math.max(settings.wireframeOpacityPercent, 45),
    wireframeVisible,
  };
}

// A retained airbox still owns its node positions and edges. Field buffers
// cannot be associated with the edited scene until the mesh is rebuilt.
export function resolveRetainedAirboxVisualizationSettings(
  settings: VisualizationTargetSettings,
): VisualizationTargetSettings {
  const pointsVisible = settings.visible && settings.pointsVisible;
  const wireframeVisible = settings.visible && settings.wireframeVisible && !pointsVisible;
  return {
    ...resolveTopologyConstrainedVisualizationSettings(settings),
    geometryScope: settings.geometryScope,
    pointsVisible,
    renderMode: pointsVisible ? "points" : wireframeVisible ? "wireframe" : "off",
    surfaceColorSource: "solid",
    viewportColorbarVisible: false,
    wireframeVisible,
  };
}

export function resolveVisualizationRenderResolution({
  effectiveSettings,
  settings,
  staleAirboxPreview = false,
  topologyFreshness,
}: {
  effectiveSettings: VisualizationTargetSettings;
  settings: VisualizationTargetSettings;
  staleAirboxPreview?: boolean;
  topologyFreshness?: VisualizationTopologyFreshness | null;
}): VisualizationRenderResolution {
  if (!topologyFreshness || topologyFreshness === "current") {
    return {
      degradedReasons: [],
      finalSettings: effectiveSettings,
      requestedSettings: settings,
    };
  }

  if (topologyFreshness === "stale" && staleAirboxPreview) {
    return {
      degradedReasons: [{
        code: "topology-stale",
        message: "Preview of the previous airbox mesh. Rebuild the shared-domain mesh to display the current scene.",
      }],
      finalSettings: resolveRetainedAirboxVisualizationSettings(effectiveSettings),
      requestedSettings: settings,
    };
  }

  return {
    degradedReasons: [
      {
        code:
          topologyFreshness === "stale"
            ? "topology-stale"
            : "topology-provenance-unknown",
        message:
          topologyFreshness === "stale"
            ? "Mesh topology is stale; rendering an edge-only ghost view."
            : "Mesh provenance is unknown; rendering an edge-only safety view.",
      },
    ],
    finalSettings: resolveTopologyConstrainedVisualizationSettings(
      effectiveSettings,
    ),
    requestedSettings: settings,
  };
}

function asRecord(value: unknown): JsonRecord | null {
  return Boolean(value) && typeof value === "object" && !Array.isArray(value)
    ? (value as JsonRecord)
    : null;
}

function asFiniteNumber(value: unknown): number | null {
  return typeof value === "number" && Number.isFinite(value) ? value : null;
}

function sceneHasDirtyGeometry(scene: JsonRecord | null): boolean {
  if (!Array.isArray(scene?.objects)) {
    return false;
  }

  return scene.objects.some((objValue) => {
    const obj = asRecord(objValue);
    if (!obj) return false;
    const tags = Array.isArray(obj.tags) ? obj.tags.map(String) : [];
    return tags.includes("mesh:dirty") || tags.includes("mesh:building");
  });
}

function sceneHasKnownObjects(scene: JsonRecord | null): boolean {
  return Array.isArray(scene?.objects) && scene.objects.length > 0;
}

function manifestCoversVisibleSceneObjects(
  scene: JsonRecord | null,
  manifest: JsonRecord | null,
  targetObjectId?: string | null,
): boolean {
  if (!Array.isArray(scene?.objects)) {
    return false;
  }

  const selectedObjectId = normalizeSceneObjectId(targetObjectId);
  const visibleSceneObjectIds = scene.objects.flatMap((item) => {
    const object = asRecord(item);
    const objectId = object?.id;
    return object &&
      object.visible !== false &&
      typeof objectId === "string" &&
      objectId.length > 0 &&
      (!selectedObjectId || objectId === selectedObjectId)
      ? [objectId]
      : [];
  });

  if (visibleSceneObjectIds.length === 0) {
    return false;
  }

  const manifestObjectIds = new Set<string>();
  const meshParts = Array.isArray(manifest?.mesh_parts)
    ? manifest.mesh_parts
    : [];
  const objectSegments = Array.isArray(manifest?.object_segments)
    ? manifest.object_segments
    : [];
  if (
    resolveManifestRenderableCarrierKind({
      meshParts,
      objectSegments,
    }) === "unavailable"
  ) {
    return false;
  }

  for (const collection of [objectSegments, meshParts]) {
    if (!Array.isArray(collection)) continue;
    for (const value of collection) {
      for (const alias of manifestCarrierOwnershipAliases(value)) {
        manifestObjectIds.add(alias);
      }
    }
  }

  return visibleSceneObjectIds.every((objectId) =>
    manifestCarrierOwnershipAliases({ object_id: objectId }).some((alias) =>
      manifestObjectIds.has(alias),
    ),
  );
}

function normalizeSceneObjectId(value: string | null | undefined): string | null {
  if (typeof value !== "string") return null;
  const trimmed = value.trim();
  if (!trimmed) return null;
  return trimmed.startsWith("object:")
    ? trimmed.slice("object:".length)
    : trimmed;
}

export function resolveManifestRenderableCarrierKind({
  meshPartCount = 0,
  meshParts,
  objectSegmentCount = 0,
  objectSegments,
}: {
  meshPartCount?: number;
  meshParts?: readonly unknown[];
  objectSegmentCount?: number;
  objectSegments?: readonly unknown[];
}): ManifestRenderableCarrierKind {
  if (meshParts || objectSegments) {
    meshPartCount = meshParts?.length ?? 0;
    const meshAliases = new Set(
      (meshParts ?? []).flatMap((part) => manifestCarrierOwnershipAliases(part)),
    );
    let unclaimedSegments = 0;
    for (const segment of objectSegments ?? []) {
      const segmentAliases = manifestCarrierOwnershipAliases(segment);
      if (!segmentAliases.some((alias) => meshAliases.has(alias))) {
        unclaimedSegments += 1;
      }
    }
    objectSegmentCount = unclaimedSegments;
  }
  if (meshPartCount > 0 && objectSegmentCount > 0) return "mixed";
  if (meshPartCount > 0) return "mesh-parts";
  if (objectSegmentCount > 0) return "object-segments";
  return "unavailable";
}

export function manifestCarrierOwnershipAliases(value: unknown): string[] {
  const record = asRecord(value);
  if (
    isVisualizationAirboxIdentity({
      geometry_id:
        typeof record?.geometry_id === "string" ? record.geometry_id : null,
      id: typeof record?.id === "string" ? record.id : null,
      object_id: typeof record?.object_id === "string" ? record.object_id : null,
      role: typeof record?.role === "string" ? record.role : null,
    })
  ) {
    return ["airbox"];
  }
  const aliases = new Set<string>();
  for (const candidate of [record?.object_id, record?.geometry_id]) {
    if (typeof candidate !== "string" || !candidate) continue;
    aliases.add(candidate);
    aliases.add(candidate.endsWith("_geom") ? candidate.slice(0, -5) : `${candidate}_geom`);
  }
  return [...aliases];
}

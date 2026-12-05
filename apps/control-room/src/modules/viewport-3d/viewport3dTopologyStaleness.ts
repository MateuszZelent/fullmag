import {
  isVisualizationTopologyCurrent,
  isVisualizationTopologyRenderable,
  resolveTopologyConstrainedVisualizationSettings,
  resolveSceneRevision,
  resolveVisualizationTopologyFreshness,
  type VisualizationTopologyFreshness,
} from "@/kernel/visualization/visualizationDisplayResolution";

import type { VisualizationTargetSettings } from "@/kernel/visualization/ObjectVisualizationController";

export function resolveViewport3DTopologyFreshness(
  scene: unknown,
  manifest: unknown,
  context: {
    domainMeta?: unknown;
    topology?: unknown;
  } = {},
): Viewport3DTopologyFreshness {
  if (
    resolveTopologyManifestRefreshKey(manifest, context) ||
    (asRecord(context.domainMeta)?.discretization === "fem" && !asRecord(manifest))
  ) {
    return "unknown";
  }
  return resolveVisualizationTopologyFreshness(scene, manifest);
}

export function resolveTopologyManifestRefreshKey(
  manifest: unknown,
  context: { domainMeta?: unknown; topology?: unknown },
): string | null {
  const published = asRecord(manifest);
  const domain = asRecord(context.domainMeta);
  const topologyFingerprint = asRecord(context.topology)?.topologyFingerprint;
  if (
    typeof topologyFingerprint === "string" &&
    typeof published?.topology_fingerprint === "string" &&
    topologyFingerprint !== published.topology_fingerprint
  ) {
    return `topology:${topologyFingerprint}`;
  }
  if (
    domain?.discretization === "fem" &&
    typeof domain.generation_id === "string" &&
    typeof published?.generation_id === "string" &&
    domain.generation_id !== published.generation_id
  ) {
    return `domain:${domain.generation_id}`;
  }
  return null;
}

export function isViewport3DTopologyCurrent(
  freshness: Viewport3DTopologyFreshness,
): boolean {
  return isVisualizationTopologyCurrent(freshness);
}

export function isViewport3DTopologyRenderable(
  freshness: Viewport3DTopologyFreshness,
): boolean {
  return isVisualizationTopologyRenderable(freshness);
}

export function resolveUnavailableTopologyVisualizationSettings(
  settings: VisualizationTargetSettings,
): VisualizationTargetSettings {
  return resolveTopologyConstrainedVisualizationSettings(settings);
}

export function resolveViewport3DTopologyFreshnessLabel(
  freshness: Viewport3DTopologyFreshness,
): string | null {
  if (freshness === "current") return null;
  if (freshness === "stale") return "topology stale";
  return "topology freshness unknown";
}

export function resolveUnknownTopologyProvenanceRefreshKey(
  scene: unknown,
  manifest: unknown,
): string | null {
  const sceneRevision = resolveSceneRevision(scene);
  const manifestRecord = asRecord(manifest);
  const manifestRevision = asFiniteNumber(manifestRecord?.revision);
  const qualifiedSceneRevision = asFiniteNumber(manifestRecord?.validated_for_scene_revision) ??
    asFiniteNumber(manifestRecord?.source_scene_revision);
  if (
    sceneRevision === null ||
    manifestRevision === null ||
    qualifiedSceneRevision !== null
  ) {
    return null;
  }

  return `${sceneRevision}:${manifestRevision}`;
}

export type Viewport3DTopologyFreshness = VisualizationTopologyFreshness;

type JsonRecord = Record<string, unknown>;

function asRecord(value: unknown): JsonRecord | null {
  return Boolean(value) && typeof value === "object" && !Array.isArray(value)
    ? (value as JsonRecord)
    : null;
}

function asFiniteNumber(value: unknown): number | null {
  return typeof value === "number" && Number.isFinite(value) ? value : null;
}

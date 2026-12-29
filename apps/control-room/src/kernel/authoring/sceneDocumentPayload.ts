import type { JsonObject, SceneResource } from "../api/apiTypes";

const SCENE_DOCUMENT_FIELDS = [
  "version", "revision", "scene", "universe", "objects", "couplings", "analysis",
  "materials", "magnetization_assets", "field_drives", "monitors", "selections",
  "magnetization_constraints", "current_modules", "current_transports",
  "spin_transports", "spin_torques", "oersted_fields", "study", "outputs", "editor",
  "antenna_port_modes", "antenna_field_solve_stages", "antenna_target_projections",
  "solved_antenna_drives", "antenna_spectrum_requests",
] as const;

/** Canonical SceneResource -> SceneDocument projection shared by history/save.
 * Resource-only metadata is excluded; the entire authored study is retained.
 */
export function sceneDocumentPayload(scene: SceneResource): JsonObject {
  const source = scene as unknown as Record<string, unknown>;
  const payload: Record<string, unknown> = {};
  for (const field of SCENE_DOCUMENT_FIELDS) {
    const serializedField = JSON.stringify(source[field]);
    if (serializedField !== undefined) payload[field] = JSON.parse(serializedField);
  }
  return payload as JsonObject;
}

/** Authoring history restores physics while retaining independently saved Results. */
export function sceneWithCurrentAnalysis(target: JsonObject, current: SceneResource): JsonObject {
  const analysis = (current as unknown as Record<string, unknown>).analysis;
  if (!analysis || typeof analysis !== "object" || Array.isArray(analysis)) {
    throw new Error("The current scene analysis registry is unavailable. History restore was stopped.");
  }
  const definitions = (analysis as Record<string, unknown>).postprocessing_definitions;
  if (definitions !== undefined && !Array.isArray(definitions)) {
    throw new Error("The current scene analysis registry is invalid. History restore was stopped.");
  }
  return { ...target, analysis: JSON.parse(JSON.stringify(analysis)) } as JsonObject;
}

/** Compare complete scene resources while excluding the independently edited registry. */
export function scenePhysicsSignature(scene: SceneResource): string {
  const { analysis: _analysis, revision: _revision, scene_revision: _sceneRevision, ...physical } =
    scene as unknown as Record<string, unknown>;
  void _analysis; void _revision; void _sceneRevision;
  const ordered = (value: unknown): unknown => Array.isArray(value) ? value.map(ordered)
    : value && typeof value === "object" ? Object.fromEntries(Object.entries(value)
      .sort(([a], [b]) => a.localeCompare(b)).map(([key, item]) => [key, ordered(item)])) : value;
  return JSON.stringify(ordered(physical));
}

import { isMicroLabDeviceRead } from "./microlab-device-fixture.mjs";

// Idempotent reads repeat after each document reload; mutation caps remain
// scenario-scoped so a reload cannot hide duplicate authoring writes.
const DOCUMENT_SCOPED_METHODS = new Set(["GET"]);

export function createInspectorRequestBudgetState() {
  return {
    cumulativeCounts: new Map(),
    documentCounts: new Map(),
    documentId: 0,
    documentLabel: "before-first-document",
  };
}

export function resetInspectorDocumentBudget(state, label) {
  state.documentId += 1;
  state.documentLabel = label;
  state.documentCounts = new Map();
  return state.documentId;
}

export function recordInspectorRequestBudget(
  state,
  { method, requestKey, requestLimit },
) {
  const cumulativeCount = incrementCount(state.cumulativeCounts, requestKey);
  const documentScoped = DOCUMENT_SCOPED_METHODS.has(method);
  const scopedCount = documentScoped
    ? incrementCount(state.documentCounts, requestKey)
    : cumulativeCount;

  return {
    count: scopedCount,
    cumulativeCount,
    documentId: state.documentId,
    exceeded: scopedCount > requestLimit,
    scope: documentScoped ? "document" : "scenario",
  };
}

// The workspace refreshes its MicroLab profile independently of model edits.
// That read remains covered by the per-document request budget and raw log.
export function countInspectorActionRequests(requests) {
  return requests.filter((request) => {
    const [method, path] = request.split(" ", 2);
    return !isMicroLabDeviceRead(path, method);
  }).length;
}

function incrementCount(counts, key) {
  const count = (counts.get(key) ?? 0) + 1;
  counts.set(key, count);
  return count;
}

// Object overrides are sent as a full list, including in Airbox updates.
export function inspectorVisualizationMutationTarget(patch) {
  if (typeof patch?.layers?.airbox?.bounds?.visible === "boolean") return "Airbox";
  if (Array.isArray(patch?.overrides) && patch.overrides.some((override) =>
    override?.scope === "object" && override.scope_id === "film" &&
      typeof override.style?.surface_color_source === "string"
  )) return "Object";
  return null;
}

// CameraRegistryController persists a complete camera snapshot after its idle
// interval. Accept only that exact payload while preparing a guard scenario.
export function isInspectorCameraPersistencePatch(patch) {
  if (!patch || typeof patch !== "object" || Array.isArray(patch) ||
    Object.keys(patch).length !== 1 || !patch.camera ||
    typeof patch.camera !== "object" || Array.isArray(patch.camera)) return false;
  const camera = patch.camera;
  const keys = ["fov_degrees", "orthographic_scale", "position", "projection", "target", "up"];
  if (Object.keys(camera).length !== keys.length ||
    !keys.every((key) => Object.hasOwn(camera, key))) return false;
  const vector = (value) => Array.isArray(value) && value.length === 3 && value.every(Number.isFinite);
  return Number.isFinite(camera.fov_degrees) && camera.fov_degrees > 0 && camera.fov_degrees < 180 &&
    (camera.orthographic_scale === null ||
      (Number.isFinite(camera.orthographic_scale) && camera.orthographic_scale > 0)) &&
    ["perspective", "orthographic"].includes(camera.projection) &&
    vector(camera.position) && vector(camera.target) && vector(camera.up) &&
    camera.up.some((value) => value !== 0) &&
    camera.position.some((value, index) => value !== camera.target[index]);
}
